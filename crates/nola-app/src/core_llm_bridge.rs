// SPDX-License-Identifier: Apache-2.0
//! Core-owned remote LLM streaming bridge for FFI (Apple) and JNI (Android).
//!
//! Consolidates OpenAI Chat Completions, OpenAI Responses (including encrypted
//! reasoning continuation replay), Anthropic Messages, and Gemini wire transport,
//! privacy redaction, retry backoff, cancellation, and reactive image-unsupported
//! HTTP 400 fallback into a single Rust Core implementation shared by all platforms.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use nola_llm::{is_image_input_unsupported_error, CallParams, LlmClient, LlmError};
use nola_types::{
    sha256_hex, FrozenSystemBlock, GenerationParams, HistoryMessage, MediaAttachment,
    ModelCapabilities, ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta,
    ModelToolCall, ProviderContinuation, StructuredModelRequest, ToolModelPayload, ToolSchema,
};
use serde_json::{json, Value};

/// Opaque handle for an in-flight Core-owned remote LLM streaming turn.
pub struct CoreLlmStream {
    rx: mpsc::Receiver<Value>,
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl CoreLlmStream {
    /// Start a remote LLM streaming turn from a canonical JSON specification.
    pub fn start(req_json: &Value) -> Result<Self, String> {
        let parsed = parse_stream_request(req_json)?;
        let client = LlmClient::new(parsed.timeout_secs)
            .map_err(|e| format!("failed to initialize Core LlmClient: {e}"))?;
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let (tx, rx) = mpsc::channel::<Value>();

        let worker = std::thread::Builder::new()
            .name("nola-core-llm-stream".into())
            .spawn(move || {
                run_stream_worker(client, parsed, worker_cancel, tx);
            })
            .map_err(|e| format!("failed to spawn Core LLM stream worker: {e}"))?;

        Ok(Self {
            rx,
            cancel,
            worker: Some(worker),
        })
    }

    /// Poll the next normalized stream event JSON, blocking up to `wait_ms`.
    pub fn poll(&self, wait_ms: u32) -> Value {
        let timeout = Duration::from_millis(u64::from(wait_ms).min(30_000));
        match self.rx.recv_timeout(timeout) {
            Ok(ev) => ev,
            Err(mpsc::RecvTimeoutError::Timeout) => json!({"kind": "idle"}),
            Err(mpsc::RecvTimeoutError::Disconnected) => json!({"kind": "eof"}),
        }
    }

    /// Cooperatively cancel the in-flight HTTP stream.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

impl Drop for CoreLlmStream {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

struct ParsedStreamRequest {
    route: ModelRouteConfig,
    request: StructuredModelRequest,
    generation: GenerationParams,
    stream: bool,
    timeout_secs: u64,
}

fn is_image_mime(mime: &str) -> bool {
    let lower = mime.trim().to_ascii_lowercase();
    lower.starts_with("image/")
}

pub(crate) fn make_attachment(name: String, mime_type: String, base64_data: String) -> MediaAttachment {
    let trimmed = base64_data.trim();
    let padding = trimmed.bytes().rev().take(2).filter(|&b| b == b'=').count();
    let raw_bytes_len = trimmed.len().saturating_mul(3) / 4;
    let raw_bytes_len = raw_bytes_len.saturating_sub(padding);
    let sha = sha256_hex(trimmed.as_bytes());
    MediaAttachment {
        mime_type,
        filename: if name.is_empty() {
            "attachment".into()
        } else {
            name
        },
        raw_bytes_len,
        bytes_base64: trimmed.to_string(),
        sha256: sha,
    }
}

fn parse_data_url_image(url: &str, idx: usize) -> Option<MediaAttachment> {
    let rest = url.strip_prefix("data:")?;
    let (meta, b64) = rest.split_once(";base64,")?;
    let mime = meta.trim();
    if mime.is_empty() || b64.is_empty() {
        return None;
    }
    let ext = mime.rsplit('/').next().unwrap_or("png");
    Some(make_attachment(
        format!("image_{idx}.{ext}"),
        mime.to_string(),
        b64.to_string(),
    ))
}

fn parse_continuation_value(
    raw: &Value,
    default_protocol: ModelProtocol,
    default_model: &str,
) -> Option<ProviderContinuation> {
    if raw.is_null() {
        return None;
    }
    if let Ok(native) = serde_json::from_value::<ProviderContinuation>(raw.clone()) {
        if !native.items.is_empty() {
            return Some(native);
        }
    }
    let obj = raw.as_object()?;
    let ns = obj
        .get("provider_namespace")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let protocol = match ns {
        "openai.responses" => ModelProtocol::OpenAiResponses,
        "anthropic.messages" => ModelProtocol::AnthropicMessages,
        "google.gemini" => ModelProtocol::Gemini,
        _ => obj
            .get("protocol")
            .and_then(|v| v.as_str())
            .and_then(ModelProtocol::parse)
            .unwrap_or(default_protocol),
    };
    let model = obj
        .get("model_id")
        .or_else(|| obj.get("model"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .unwrap_or(default_model)
        .to_string();
    let response_id = obj
        .get("response_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);
    let items = raw
        .pointer("/state/response_items")
        .or_else(|| obj.get("items"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if items.is_empty() {
        return None;
    }
    Some(ProviderContinuation {
        protocol,
        model,
        response_id,
        items,
    })
}

fn serialize_continuation_for_clients(cont: &ProviderContinuation) -> Value {
    let ns = match cont.protocol {
        ModelProtocol::OpenAiResponses | ModelProtocol::SiwcResponses => "openai.responses",
        ModelProtocol::AnthropicMessages => "anthropic.messages",
        ModelProtocol::Gemini => "google.gemini",
        ModelProtocol::OpenAiChat => "openai.chat",
    };
    json!({
        "protocol": cont.protocol.as_str(),
        "model": cont.model,
        "model_id": cont.model,
        "response_id": cont.response_id,
        "items": cont.items,
        "provider_namespace": ns,
        "state": {
            "response_items": cont.items,
        },
        "integrity_kind": "encrypted",
        "compaction_policy": "clear_on_compaction",
    })
}

pub(crate) fn parse_tool_schema(raw: &Value) -> Option<ToolSchema> {
    let obj = raw.as_object()?;
    let func = obj
        .get("function")
        .and_then(|v| v.as_object())
        .unwrap_or(obj);
    let name = func
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let description = func
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let parameters = func
        .get("parameters")
        .cloned()
        .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
    Some(ToolSchema {
        name,
        description,
        parameters,
    })
}

fn parse_stream_request(req: &Value) -> Result<ParsedStreamRequest, String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "Core LLM stream request must be a JSON object".to_string())?;
    let endpoint = obj
        .get("endpoint")
        .or_else(|| obj.get("base_url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty 'endpoint'".to_string())?
        .to_string();
    let model = obj
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing non-empty 'model'".to_string())?
        .to_string();
    let api_key = obj
        .get("api_key")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let protocol_str = obj
        .get("protocol")
        .or_else(|| obj.get("wire_protocol"))
        .and_then(|v| v.as_str())
        .unwrap_or("openai_chat");
    let protocol = ModelProtocol::parse(protocol_str)
        .ok_or_else(|| format!("unsupported wire protocol '{protocol_str}'"))?;

    let explicit_caps: Option<ModelCapabilities> = obj
        .get("capabilities")
        .or_else(|| obj.get("execution_capabilities"))
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let mut capabilities = explicit_caps.clone().unwrap_or_default();

    let context_window = crate::model_catalog::resolve_model_context_window(
        obj.get("context_window")
            .and_then(|v| v.as_u64())
            .map(|n| n as usize),
        &endpoint,
        &model,
        true,
    );
    let compact_threshold_tokens = obj
        .get("compact_threshold_tokens")
        .or_else(|| obj.get("compactThresholdTokens"))
        .or_else(|| obj.get("auto_compact_threshold_tokens"))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n >= 1_024);
    let max_output_tokens = obj
        .get("max_output_tokens")
        .or_else(|| obj.get("max_completion_tokens"))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n > 0);
    let temperature = obj.get("temperature").and_then(|v| v.as_f64());
    let top_p = obj
        .get("top_p")
        .or_else(|| obj.get("topP"))
        .and_then(|v| v.as_f64());
    let top_k = obj
        .get("top_k")
        .or_else(|| obj.get("topK"))
        .and_then(|v| v.as_u64())
        .filter(|&n| n >= 1)
        .and_then(|n| u32::try_from(n).ok());
    capabilities.sampling_parameters = crate::model_catalog::resolve_sampling_parameters_capability(
        explicit_caps.as_ref(),
        &endpoint,
        &model,
        temperature.is_some() || top_p.is_some() || top_k.is_some(),
        true,
    );
    let reasoning_effort = obj
        .get("reasoning_effort")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let prompt_cache_key = obj
        .get("prompt_cache_key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    let route = ModelRouteConfig {
        connection_id: obj
            .get("connection_id")
            .and_then(|v| v.as_str())
            .unwrap_or("core_ffi")
            .to_string(),
        protocol,
        endpoint,
        api_key,
        model: model.clone(),
        context_window,
        compact_threshold_tokens,
        max_output_tokens,
        temperature,
        top_p,
        top_k,
        reasoning_effort,
        prompt_cache_key,
        capabilities,
    };

    let mut frozen_system_prefix: Vec<FrozenSystemBlock> = Vec::new();
    if let Some(sys) = obj
        .get("system_prompt")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        frozen_system_prefix.push(FrozenSystemBlock {
            id: "system_prompt".into(),
            text: sys.to_string(),
        });
    }

    let top_level_cont = obj
        .get("provider_continuation")
        .and_then(|v| parse_continuation_value(v, protocol, &model));

    let mut history: Vec<HistoryMessage> = Vec::new();
    let mut call_name_by_id: HashMap<String, String> = HashMap::new();
    if let Some(msgs) = obj.get("messages").and_then(|v| v.as_array()) {
        for (msg_idx, m) in msgs.iter().enumerate() {
            let role = m
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("user")
                .trim()
                .to_ascii_lowercase();
            match role.as_str() {
                "system" | "developer" => {
                    let text = extract_text_content(m.get("content"));
                    if !text.trim().is_empty() {
                        frozen_system_prefix.push(FrozenSystemBlock {
                            id: format!("sys_{msg_idx}"),
                            text,
                        });
                    }
                }
                "user" => {
                    let (text, media) = extract_text_and_media(m.get("content"));
                    history.push(HistoryMessage::User {
                        content: text,
                        media,
                    });
                }
                "assistant" => {
                    let content = extract_text_content(m.get("content"));
                    let reasoning = m
                        .get("reasoning")
                        .or_else(|| m.get("reasoning_content"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    let mut tool_calls = Vec::new();
                    if let Some(tcs) = m.get("tool_calls").and_then(|v| v.as_array()) {
                        for (tc_idx, tc) in tcs.iter().enumerate() {
                            let call_id = tc
                                .get("id")
                                .or_else(|| tc.get("call_id"))
                                .and_then(|v| v.as_str())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("call_{msg_idx}_{tc_idx}"));
                            let func = tc.get("function").and_then(|v| v.as_object());
                            let name = func
                                .and_then(|f| f.get("name"))
                                .or_else(|| tc.get("name"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let raw_args = func
                                .and_then(|f| f.get("arguments"))
                                .or_else(|| tc.get("arguments"));
                            let arguments = match raw_args {
                                Some(Value::String(s)) => {
                                    serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({}))
                                }
                                Some(v @ Value::Object(_)) => v.clone(),
                                _ => json!({}),
                            };
                            if !name.is_empty() {
                                call_name_by_id.insert(call_id.clone(), name.clone());
                                tool_calls.push(ModelToolCall {
                                    call_id,
                                    name,
                                    arguments,
                                });
                            }
                        }
                    }
                    let continuation = m
                        .get("continuation")
                        .or_else(|| m.get("provider_continuation"))
                        .and_then(|v| parse_continuation_value(v, protocol, &model));
                    history.push(HistoryMessage::Assistant {
                        content,
                        reasoning,
                        tool_calls,
                        continuation,
                    });
                }
                "tool" => {
                    let call_id = m
                        .get("tool_call_id")
                        .or_else(|| m.get("call_id"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let tool_name = m
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                        .or_else(|| call_name_by_id.get(&call_id).cloned())
                        .unwrap_or_else(|| "tool".to_string());
                    let (text, media) = extract_text_and_media(m.get("content"));
                    let payload = match serde_json::from_str::<Value>(&text) {
                        Ok(v @ Value::Object(_)) => {
                            ToolModelPayload::structured(v, text.lines().next().unwrap_or(""))
                        }
                        _ => ToolModelPayload::text(text),
                    };
                    let is_error = m
                        .get("is_error")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    history.push(HistoryMessage::Tool {
                        call_id,
                        tool_name,
                        payload,
                        is_error,
                        media,
                    });
                }
                _ => {}
            }
        }
    }

    // Attach top-level continuation to the most recent Assistant turn if not already set.
    if let Some(cont) = top_level_cont {
        if let Some(HistoryMessage::Assistant { continuation, .. }) = history
            .iter_mut()
            .rev()
            .find(|m| matches!(m, HistoryMessage::Assistant { .. }))
        {
            if continuation.is_none() {
                *continuation = Some(cont);
            }
        }
    }

    // Attach top-level attachments onto the trailing User message (creating one if needed).
    if let Some(atts) = obj.get("attachments").and_then(|v| v.as_array()) {
        let mut parsed_atts = Vec::new();
        for att in atts {
            let Some(aobj) = att.as_object() else { continue };
            let name = aobj
                .get("name")
                .or_else(|| aobj.get("filename"))
                .and_then(|v| v.as_str())
                .unwrap_or("attachment")
                .to_string();
            let mime = aobj
                .get("mime_type")
                .or_else(|| aobj.get("mimeType"))
                .and_then(|v| v.as_str())
                .unwrap_or("application/octet-stream")
                .to_string();
            let b64 = aobj
                .get("base64_data")
                .or_else(|| aobj.get("base64Data"))
                .or_else(|| aobj.get("bytes_base64"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !b64.is_empty() {
                parsed_atts.push(make_attachment(name, mime, b64));
            }
        }
        if !parsed_atts.is_empty() {
            if let Some(HistoryMessage::User { media, .. }) = history
                .iter_mut()
                .rev()
                .find(|m| matches!(m, HistoryMessage::User { .. }))
            {
                media.extend(parsed_atts);
            } else {
                history.push(HistoryMessage::User {
                    content: String::new(),
                    media: parsed_atts,
                });
            }
        }
    }

    let prefix_stable_tools: Vec<ToolSchema> = obj
        .get("tools")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(parse_tool_schema).collect())
        .unwrap_or_default();

    let mut generation = GenerationParams::default();
    if let Some(gen_obj) = obj.get("generation").and_then(|v| v.as_object()) {
        if let Some(seed) = gen_obj.get("seed").and_then(|v| v.as_i64()) {
            generation.seed = Some(seed);
        }
        if let Some(stops) = gen_obj.get("stop").and_then(|v| v.as_array()) {
            generation.stop = stops
                .iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect();
        }
        generation.top_k = gen_obj
            .get("top_k")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32);
        generation.repetition_penalty = gen_obj
            .get("repetition_penalty")
            .and_then(|v| v.as_f64())
            .map(|v| v as f32);
    }

    let request = StructuredModelRequest {
        frozen_system_prefix,
        prefix_stable_tools,
        history,
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: max_output_tokens.unwrap_or(16_384),
        json_schema: obj.get("json_schema").cloned().filter(|v| !v.is_null()),
    };

    let stream = obj.get("stream").and_then(|v| v.as_bool()).unwrap_or(true);
    let timeout_secs = obj
        .get("timeout_secs")
        .and_then(|v| v.as_u64())
        .unwrap_or(180)
        .clamp(10, 900);

    Ok(ParsedStreamRequest {
        route,
        request,
        generation,
        stream,
        timeout_secs,
    })
}

fn extract_text_content(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut out = String::new();
            for p in parts {
                if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(t);
                }
            }
            out
        }
        _ => String::new(),
    }
}

fn extract_text_and_media(val: Option<&Value>) -> (String, Vec<MediaAttachment>) {
    match val {
        Some(Value::String(s)) => (s.clone(), Vec::new()),
        Some(Value::Array(parts)) => {
            let mut text = String::new();
            let mut media = Vec::new();
            for (idx, p) in parts.iter().enumerate() {
                if let Some(t) = p.get("text").and_then(|v| v.as_str()) {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(t);
                } else if let Some(url) = p
                    .pointer("/image_url/url")
                    .or_else(|| p.get("image_url"))
                    .and_then(|v| v.as_str())
                {
                    if let Some(att) = parse_data_url_image(url, idx) {
                        media.push(att);
                    }
                }
            }
            (text, media)
        }
        _ => (String::new(), Vec::new()),
    }
}

fn strip_image_media_from_request(req: &mut StructuredModelRequest, model: &str) -> bool {
    let mut stripped_any = false;
    for msg in &mut req.history {
        match msg {
            HistoryMessage::User { content, media } => {
                let mut dropped_names = Vec::new();
                media.retain(|att| {
                    if is_image_mime(&att.mime_type) {
                        dropped_names.push(att.filename.clone());
                        false
                    } else {
                        true
                    }
                });
                if !dropped_names.is_empty() {
                    stripped_any = true;
                    let note = format!(
                        "[Media omitted: provider rejected image input for model '{}' ({})]",
                        model,
                        dropped_names.join(", ")
                    );
                    if !content.is_empty() {
                        content.push('\n');
                    }
                    content.push_str(&note);
                }
            }
            HistoryMessage::Tool { payload, media, .. } => {
                let mut dropped_names = Vec::new();
                media.retain(|att| {
                    if is_image_mime(&att.mime_type) {
                        dropped_names.push(att.filename.clone());
                        false
                    } else {
                        true
                    }
                });
                if !dropped_names.is_empty() {
                    stripped_any = true;
                    let note = format!(
                        "Omitted image(s) ({}) because provider rejected image input for model '{}'",
                        dropped_names.join(", "),
                        model
                    );
                    let cur = std::mem::replace(payload, ToolModelPayload::text(""));
                    *payload = match cur {
                        ToolModelPayload::Structured {
                            mut model_data,
                            ui_summary,
                        } => {
                            if let Some(map) = model_data.as_object_mut() {
                                map.insert("media_omitted".into(), json!([note]));
                            }
                            ToolModelPayload::structured(model_data, ui_summary)
                        }
                        ToolModelPayload::Text(mut t) => {
                            if !t.is_empty() {
                                t.push('\n');
                            }
                            t.push_str(&format!("[{note}]"));
                            ToolModelPayload::text(t)
                        }
                    };
                }
            }
            HistoryMessage::Assistant { .. } => {}
        }
    }
    stripped_any
}

fn stop_reason_str(sr: ModelStopReason) -> &'static str {
    match sr {
        ModelStopReason::Stop => "stop",
        ModelStopReason::ToolCalls => "tool_calls",
        ModelStopReason::OutputLimit => "output_limit",
        ModelStopReason::ContentFilter => "content_filter",
    }
}

fn run_stream_worker(
    client: LlmClient,
    mut parsed: ParsedStreamRequest,
    cancel: Arc<AtomicBool>,
    tx: mpsc::Sender<Value>,
) {
    let mut retried_image_fallback = false;
    loop {
        let reset_tx = tx.clone();
        let call_params = CallParams {
            generation: parsed.generation.clone(),
            cancel: Some(Arc::clone(&cancel)),
            on_stream_reset: Some(Arc::new(move || {
                let _ = reset_tx.send(json!({"kind": "stream_reset"}));
            })),
            ..Default::default()
        };

        let mut call_index_by_id: HashMap<String, usize> = HashMap::new();
        let mut call_name_by_id: HashMap<String, String> = HashMap::new();
        let mut next_call_idx = 0usize;

        let res = client.complete_with_call_params(
            &parsed.route,
            &parsed.request,
            &call_params,
            parsed.stream,
            &mut |delta| match delta {
                ModelStreamDelta::Text(text) if !text.is_empty() => {
                    let _ = tx.send(json!({"kind": "text_delta", "text": text}));
                }
                ModelStreamDelta::Reasoning(text) if !text.is_empty() => {
                    let _ = tx.send(json!({"kind": "reasoning_delta", "text": text}));
                }
                ModelStreamDelta::ToolCallStart { call_id, name } => {
                    let idx = *call_index_by_id.entry(call_id.clone()).or_insert_with(|| {
                        let i = next_call_idx;
                        next_call_idx += 1;
                        i
                    });
                    call_name_by_id.insert(call_id.clone(), name.clone());
                    let _ = tx.send(json!({
                        "kind": "tool_call_delta",
                        "index": idx,
                        "call_id": call_id,
                        "name": name,
                        "arguments_delta": "",
                    }));
                }
                ModelStreamDelta::ToolCallArgsDelta { call_id, delta } => {
                    let idx = *call_index_by_id.entry(call_id.clone()).or_insert_with(|| {
                        let i = next_call_idx;
                        next_call_idx += 1;
                        i
                    });
                    let name = call_name_by_id.get(&call_id).cloned().unwrap_or_default();
                    let _ = tx.send(json!({
                        "kind": "tool_call_delta",
                        "index": idx,
                        "call_id": call_id,
                        "name": name,
                        "arguments_delta": delta,
                    }));
                }
                _ => {}
            },
        );

        match res {
            Ok(resp) => {
                if resp.usage.usage_reported
                    || resp.usage.input_tokens > 0
                    || resp.usage.output_tokens > 0
                {
                    let _ = tx.send(json!({
                        "kind": "usage",
                        "input_tokens": resp.usage.input_tokens,
                        "output_tokens": resp.usage.output_tokens,
                        "cache_read_tokens": resp.usage.cache_read_tokens,
                        "cache_write_tokens": resp.usage.cache_write_tokens,
                        "reasoning_tokens": resp.usage.reasoning_tokens,
                        "usage_reported": resp.usage.usage_reported,
                    }));
                }
                let cont_json = resp
                    .continuation
                    .as_ref()
                    .map(serialize_continuation_for_clients);
                if let Some(ref c) = cont_json {
                    let _ = tx.send(json!({
                        "kind": "continuation",
                        "value": c,
                    }));
                }
                let tool_calls_json: Vec<Value> = resp
                    .tool_calls
                    .iter()
                    .map(|tc| {
                        json!({
                            "call_id": tc.call_id,
                            "name": tc.name,
                            "arguments": tc.arguments,
                        })
                    })
                    .collect();
                let _ = tx.send(json!({
                    "kind": "completed",
                    "stop_reason": stop_reason_str(resp.stop_reason),
                    "response_id": resp.response_id,
                    "response_model": resp.response_model,
                    "content": resp.content,
                    "reasoning": resp.reasoning,
                    "tool_calls": tool_calls_json,
                    "usage": {
                        "input_tokens": resp.usage.input_tokens,
                        "output_tokens": resp.usage.output_tokens,
                        "cache_read_tokens": resp.usage.cache_read_tokens,
                        "cache_write_tokens": resp.usage.cache_write_tokens,
                        "reasoning_tokens": resp.usage.reasoning_tokens,
                        "usage_reported": resp.usage.usage_reported,
                    },
                    "continuation": cont_json,
                }));
                break;
            }
            Err(err)
                if !retried_image_fallback
                    && parsed.route.capabilities.image_input
                    && is_image_input_unsupported_error(&err)
                    && strip_image_media_from_request(&mut parsed.request, &parsed.route.model) =>
            {
                parsed.route.capabilities.image_input = false;
                retried_image_fallback = true;
                let _ = tx.send(json!({"kind": "stream_reset"}));
                continue;
            }
            Err(LlmError::Cancelled) => {
                let _ = tx.send(json!({
                    "kind": "error",
                    "code": "cancelled",
                    "status_code": Value::Null,
                    "retryable": false,
                    "message": "request cancelled",
                }));
                break;
            }
            Err(err) => {
                let (code, status_code, retryable) = match &err {
                    LlmError::Status { status, .. } => (
                        "provider_http_error",
                        json!(*status),
                        matches!(*status, 408 | 429 | 500..=599),
                    ),
                    LlmError::Media(_) => ("media_error", Value::Null, false),
                    LlmError::Wire(_) => ("wire_error", Value::Null, false),
                    LlmError::Http(_) => ("network_error", Value::Null, true),
                    LlmError::RepetitiveReasoning => {
                        ("repetitive_reasoning", Value::Null, true)
                    }
                    LlmError::Cancelled => ("cancelled", Value::Null, false),
                    LlmError::Io(_) => ("network_error", Value::Null, true),
                    LlmError::Json(_) => ("wire_error", Value::Null, false),
                };
                let _ = tx.send(json!({
                    "kind": "error",
                    "code": code,
                    "status_code": status_code,
                    "retryable": retryable,
                    "message": err.to_string(),
                }));
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn core_llm_stream_handles_reactive_image_400_fallback_end_to_end() {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let attempts = Arc::new(AtomicUsize::new(0));
        let attempts_srv = Arc::clone(&attempts);

        let srv_handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let mut req = server.recv().unwrap();
                let mut body = String::new();
                req.as_reader().read_to_string(&mut body).unwrap();
                let n = attempts_srv.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    assert!(
                        body.contains("image_url"),
                        "first request must optimistically send image_url: {body}"
                    );
                    let resp = tiny_http::Response::from_string(
                        r#"{"error":{"message":"model 'text-only-v1' does not support image_url inputs"}}"#,
                    )
                    .with_status_code(400);
                    req.respond(resp).unwrap();
                } else {
                    assert!(
                        !body.contains("image_url"),
                        "retry request must strip image_url: {body}"
                    );
                    assert!(
                        body.contains("Media omitted"),
                        "retry request must carry omission note: {body}"
                    );
                    let sse = concat!(
                        "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{\"content\":\"Hello after fallback\"},\"finish_reason\":null}]}\n\n",
                        "data: {\"id\":\"c1\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":4}}\n\n",
                        "data: [DONE]\n\n"
                    );
                    let header = tiny_http::Header::from_bytes(
                        &b"Content-Type"[..],
                        &b"text/event-stream"[..],
                    )
                    .unwrap();
                    let resp = tiny_http::Response::from_string(sse).with_header(header);
                    req.respond(resp).unwrap();
                }
            }
        });

        let stream = CoreLlmStream::start(&json!({
            "protocol": "openai_chat",
            "endpoint": format!("http://{addr}/v1"),
            "api_key": "test-key",
            "model": "text-only-v1",
            "stream": true,
            "messages": [{"role": "user", "content": "describe this"}],
            "attachments": [{"name": "score.png", "mime_type": "image/png", "base64_data": "iVBORw0KGgo="}]
        }))
        .unwrap();

        let mut events = Vec::new();
        for _ in 0..64 {
            let ev = stream.poll(2000);
            let kind = ev["kind"].as_str().unwrap_or("").to_string();
            events.push(ev);
            if kind == "completed" || kind == "error" || kind == "eof" {
                break;
            }
        }
        srv_handle.join().unwrap();

        assert_eq!(attempts.load(Ordering::SeqCst), 2);
        assert!(events.iter().any(|e| e["kind"] == "stream_reset"));
        assert!(events
            .iter()
            .any(|e| e["kind"] == "text_delta" && e["text"] == "Hello after fallback"));
        let completed = events
            .iter()
            .find(|e| e["kind"] == "completed")
            .expect("must emit completed event");
        assert_eq!(completed["content"], "Hello after fallback");
        assert_eq!(completed["stop_reason"], "stop");
    }
}
