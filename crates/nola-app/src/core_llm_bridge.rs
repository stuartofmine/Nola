// SPDX-License-Identifier: AGPL-3.0-only
//! Core-owned remote LLM streaming bridge for FFI (Apple) and JNI (Android).
//!
//! Consolidates OpenAI Chat Completions, OpenAI Responses (including encrypted
//! reasoning continuation replay), Anthropic Messages, and Gemini wire transport,
//! privacy redaction, retry backoff, cancellation, and reactive image-unsupported
//! HTTP 400 fallback into a single Rust Core implementation shared by all platforms.

use crate::json_args::JsonValueExt;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::Duration;

use nola_llm::{is_image_input_unsupported_error, CallParams, LlmClient, LlmError};
use crate::turn_attachments::{push_unique_media, validated_media, TurnAttachments};
use nola_types::{
    FrozenSystemBlock, GenerationParams, HistoryMessage, MediaAttachment,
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
    pub fn start(req_json: &Value, store: &nola_store::Store) -> Result<Self, String> {
        let parsed = parse_stream_request(req_json, store).map_err(|reason| {
            crate::reasons::explain(&reason, crate::tui::i18n::TuiLocale::from_lang_str(req_json.str_or(&["locale"], crate::tui::tool_locale(None))))
        })?;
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

fn parse_data_url_image(url: &str, idx: usize) -> Option<MediaAttachment> {
    let rest = url.strip_prefix("data:")?;
    let (meta, b64) = rest.split_once(";base64,")?;
    let mime = meta.trim();
    if mime.is_empty() || b64.is_empty() {
        return None;
    }
    let ext = mime.rsplit('/').next().unwrap_or("png");
    validated_media(&format!("image_{idx}.{ext}"), mime, b64)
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
    let ns = obj.str_or(&["provider_namespace"], "");
    let protocol = match ns {
        "openai.responses" => ModelProtocol::OpenAiResponses,
        "anthropic.messages" => ModelProtocol::AnthropicMessages,
        "google.gemini" => ModelProtocol::Gemini,
        _ => obj.str_any(&["protocol"])
            .and_then(ModelProtocol::parse)
            .unwrap_or(default_protocol),
    };
    let model = obj.str_any(&["model_id", "model"])
        .filter(|s| !s.is_empty())
        .unwrap_or(default_model)
        .to_string();
    let response_id = obj.str_any(&["response_id"])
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
        ModelProtocol::AntigravityAcp => "google.antigravity_acp",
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
    let name = func.str_non_empty(&["name"])?
        .to_string();
    let description = func.str_or(&["description"], "")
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

/// Both native agent turns and direct inference use the same provider contract.
pub(crate) fn native_route(
    store: &nola_store::Store,
    obj: &serde_json::Map<String, Value>,
    endpoint: &str,
    model: &str,
    default_connection: &str,
) -> Result<ModelRouteConfig, String> {
    let local = endpoint.is_empty();
    // Device callbacks and independent native endpoints have no Core binding.
    // A scoped request naming a Core account must still match the saved route.
    if !local {
        if let Some(id) = obj.str_non_empty(&["connection_id"]) {
            crate::config::check_model_binding(store, id, endpoint, model)?;
            let saved = store.get_kv(crate::config::KV_APPLIED_CONFIG).map_err(|e| e.to_string())?;
            if let Some(conn) = saved.as_ref().and_then(|v| v["llm"]["connections"].as_array())
                .and_then(|rows| rows.iter().find(|c| c["id"] == id))
            {
                if conn.str_or(&["endpoint"], "").trim_end_matches('/') != endpoint.trim_end_matches('/') {
                    return Err("model_not_configured".into());
                }
            } else if crate::config::removed_connection(store, id)? {
                return Err("model_not_configured".into());
            }
        }
    }
    let api_key = obj.str_or(&["api_key"], "")
        .to_string();
    let protocol_str = obj.str_or(&["protocol", "wire_protocol"], "openai_chat");
    let protocol = ModelProtocol::parse(protocol_str)
        .ok_or_else(|| format!("unsupported wire protocol '{protocol_str}'"))?;

    let explicit_caps: Option<ModelCapabilities> = obj
        .get("capabilities")
        .or_else(|| obj.get("execution_capabilities"))
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value(v.clone()))
        .transpose().map_err(|e| format!("invalid model capabilities: {e}"))?;


    let context_window = crate::model_catalog::resolve_model_context_window(
        obj.u64_any(&["context_window"])
            .map(|n| n as usize),
        endpoint,
        model,
        !local,
    );
    let compact_threshold_tokens = obj.u64_any(&["compact_threshold_tokens", "compactThresholdTokens", "auto_compact_threshold_tokens"])
        .map(|n| n as usize)
        .filter(|&n| n >= 1_024);
    let max_output_tokens = obj.u64_any(&["max_output_tokens", "max_completion_tokens"])
        .map(|n| n as usize)
        .filter(|&n| n > 0);
    let temperature = obj.get("temperature").and_then(|v| v.as_f64());
    let top_p = obj
        .get("top_p")
        .or_else(|| obj.get("topP"))
        .and_then(|v| v.as_f64());
    let top_k = obj.u64_any(&["top_k", "topK"])
        .filter(|&n| n >= 1)
        .and_then(|n| u32::try_from(n).ok());
    let sampling_parameters = crate::model_catalog::resolve_sampling_parameters_capability(
        explicit_caps.as_ref(),
        endpoint,
        model,
        temperature.is_some() || top_p.is_some() || top_k.is_some(),
        !local,
    );
    let reasoning_effort = obj.str_non_empty(&["reasoning_effort"])
        .map(ToString::to_string);
    let prompt_cache_key = obj.str_non_empty(&["prompt_cache_key"])
        .map(ToString::to_string)
        .or_else(|| {
            let digest = obj.str_non_empty(&["stable_prompt_digest"])?;
            if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let url = url::Url::parse(endpoint).ok()?;
            let host = url.host_str()?;
            let prefix = obj.str_non_empty(&["prompt_cache_key_prefix"]).unwrap_or("nola");
            let namespace = (prefix, host, model, digest.to_ascii_lowercase());
            Some(nola_types::sha256_hex(&serde_json::to_vec(&namespace).ok()?))
        });

    let mut capabilities = explicit_caps
        .unwrap_or_else(|| crate::model_catalog::infer_model_capabilities(model, None));
    capabilities.sampling_parameters = sampling_parameters;
    let mut headers = std::collections::BTreeMap::new();
    if let Some(hobj) = obj.get("headers").and_then(Value::as_object) {
        for (k, v) in hobj {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                let key = k.trim();
                if !key.is_empty() {
                    headers.insert(key.to_string(), s.to_string());
                }
            }
        }
    }
    let connection_id = match obj.str_non_empty(&["connection_id"]) {
        Some(id) => id.to_owned(),
        None if local => default_connection.to_owned(),
        None => crate::model_control::profiles::native_endpoint_id(store, endpoint, model)?.unwrap_or_else(|| default_connection.to_owned()),
    };
    let data_tier = nola_store::data_tier::connection_tier(store, &connection_id).map_err(|e| e.to_string())?;
    Ok(ModelRouteConfig {
        connection_id,
        protocol,
        endpoint: if local { "local://on-device" } else { endpoint }.to_owned(),
        api_key,
        model: model.to_owned(),
        context_window,
        compact_threshold_tokens,
        max_output_tokens,
        temperature,
        top_p,
        top_k,
        reasoning_effort,
        prompt_cache_key,
        capabilities,
        headers,
        data_tier, generation: Default::default(),
    })
}

pub(crate) fn parse_generation(obj: &serde_json::Map<String, Value>) -> Result<GenerationParams, String> {
    obj.get("generation").filter(|v| !v.is_null()).map_or_else(|| Ok(GenerationParams::default()), generation_params)
}

pub(crate) fn generation_params(raw: &Value) -> Result<GenerationParams, String> {
    let generation: GenerationParams = serde_json::from_value(raw.clone())
        .map_err(|e| format!("invalid generation parameters: {e}"))?;
    if [generation.presence_penalty, generation.frequency_penalty].into_iter()
        .flatten().any(|v| !(-2.0..=2.0).contains(&v)) {
        return Err("sampling penalty outside -2..2".into());
    }
    Ok(generation)
}

fn parse_stream_request(req: &Value, store: &nola_store::Store) -> Result<ParsedStreamRequest, String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "Core LLM stream request must be a JSON object".to_string())?;
    let endpoint = obj.str_non_empty(&["endpoint", "base_url"])
        .ok_or_else(|| "missing non-empty 'endpoint'".to_string())?;
    let model = obj.str_non_empty(&["model"])
        .ok_or_else(|| "missing non-empty 'model'".to_string())?;
    let route = if crate::model_control::chatgpt_plan::is_plan_reference(endpoint)
        || crate::model_control::chatgpt_plan::is_plan_reference(model)
    {
        crate::model_control::chatgpt_plan::native_route(
            store, obj, endpoint, model,
        )?
    } else {
        native_route(store, obj, endpoint, model, "core_ffi")?
    };

    let mut frozen_system_prefix: Vec<FrozenSystemBlock> = Vec::new();
    if let Some(sys) = obj.str_any(&["system_prompt"])
        .filter(|s| !s.trim().is_empty())
    {
        frozen_system_prefix.push(FrozenSystemBlock {
            id: "system_prompt".into(),
            text: sys.to_string(),
        });
    }

    let top_level_cont = obj
        .get("provider_continuation")
        .and_then(|v| parse_continuation_value(v, route.protocol, &route.model));

    let mut history: Vec<HistoryMessage> = Vec::new();
    let mut call_name_by_id: HashMap<String, String> = HashMap::new();
    if let Some(msgs) = obj.arr_any(&["messages"]) {
        for (msg_idx, m) in msgs.iter().enumerate() {
            let role = m.str_or(&["role"], "user")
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
                    let reasoning = m.str_any(&["reasoning", "reasoning_content"])
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string);
                    let mut tool_calls = Vec::new();
                    if let Some(tcs) = m.arr_any(&["tool_calls"]) {
                        for (tc_idx, tc) in tcs.iter().enumerate() {
                            let call_id = tc.str_any(&["id", "call_id"])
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
                        .and_then(|v| parse_continuation_value(v, route.protocol, &route.model));
                    history.push(HistoryMessage::Assistant {
                        content,
                        reasoning,
                        tool_calls,
                        continuation,
                    });
                }
                "tool" => {
                    let call_id = m.str_or(&["tool_call_id", "call_id"], "")
                        .to_string();
                    let tool_name = m.str_any(&["name"])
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
                    let is_error = m.bool_any(&["is_error"])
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

    // Direct streams have no tool executor. Inline documents rather than
    // handing the provider a read_file reference it cannot resolve.
    if let Some(atts) = obj.arr_any(&["attachments"]).filter(|items| !items.is_empty()) {
        let input = TurnAttachments::prepare(Vec::new(), atts, &|mime| nola_llm::takes_media(&route, mime), false);
        if let Some(HistoryMessage::User { content, media }) = history
            .iter_mut()
            .rev()
            .find(|m| matches!(m, HistoryMessage::User { .. }))
        {
            *content = input.render(content, None);
            for item in input.media {
                push_unique_media(media, item);
            }
        } else {
            history.push(HistoryMessage::User {
                content: input.render("", None),
                media: input.media,
            });
        }
    }

    let prefix_stable_tools: Vec<ToolSchema> = obj.arr_any(&["tools"])
        .map(|arr| arr.iter().filter_map(parse_tool_schema).collect())
        .unwrap_or_default();

    let mut generation = parse_generation(obj)?;
    use nola_types::ToolChoice;
    generation.parallel_tool_calls = obj.bool_any(&["parallel_tool_calls"]);
    generation.tool_choice = match obj.get("tool_choice") {
        None | Some(Value::Null) => None,
        Some(Value::String(mode)) => Some(match mode.as_str() {
            "auto" => ToolChoice::Auto,
            "none" => ToolChoice::Disabled,
            "required" => ToolChoice::Required,
            _ => return Err("unsupported tool_choice".into()),
        }),
        Some(choice) if choice["type"] == "function" => {
            let name = choice["function"]["name"].as_str().or_else(|| choice["name"].as_str())
                .filter(|name| prefix_stable_tools.iter().any(|tool| tool.name == *name))
                .ok_or_else(|| "tool_choice must reference a supplied tool".to_string())?;
            Some(ToolChoice::Named(name.to_owned()))
        }
        _ => return Err("invalid tool_choice".into()),
    };
    if matches!(generation.tool_choice, Some(ToolChoice::Required | ToolChoice::Named(_)))
        && (!route.capabilities.tool_calls || prefix_stable_tools.is_empty()) {
        return Err("required tool is unavailable".into());
    }

    let request = StructuredModelRequest {
        frozen_system_prefix,
        prefix_stable_tools,
        history,
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: route.max_output_tokens.unwrap_or(16_384),
        json_schema: obj.get("json_schema").cloned().filter(|v| !v.is_null()),
    };

    // A chat runs in the turn engine. What comes here is a task that an app wrote, such as a
    // summary of the calendar, and Core cannot tell which part of it is the text of a chat.
    if request_route_is_limited(&route, &request) { return Err(nola_types::data_tier::CHAT_TEXT_ONLY.into()); }

    let stream = obj.bool_any(&["stream"]).unwrap_or(true);
    let timeout_secs = obj.u64_any(&["timeout_secs"])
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

fn request_route_is_limited(route: &ModelRouteConfig, request: &StructuredModelRequest) -> bool {
    route.receives_only_chat_text() && !(request.frozen_system_prefix.is_empty() && request.prefix_stable_tools.is_empty()
        && nola_types::data_tier::is_chat_text(&request.history))
}

fn extract_text_content(val: Option<&Value>) -> String {
    match val {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => {
            let mut out = String::new();
            for p in parts {
                if let Some(t) = p.str_any(&["text"]) {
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
                if let Some(t) = p.str_any(&["text"]) {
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
        let reset_pending = Arc::new(AtomicBool::new(false));
        let reset_signal = Arc::clone(&reset_pending);
        let call_params = CallParams {
            generation: parsed.generation.clone(),
            cancel: Some(Arc::clone(&cancel)),
            on_stream_reset: Some(Arc::new(move || {
                reset_signal.store(true, Ordering::Release);
                let _ = reset_tx.send(json!({"kind": "stream_reset"}));
            })),
            ..Default::default()
        };

        let mut call_index_by_id: HashMap<String, usize> = HashMap::new();
        let mut call_name_by_id: HashMap<String, String> = HashMap::new();
        let mut call_args_emitted: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut next_call_idx = 0usize;

        let res = client.complete_with_call_params(
            &parsed.route,
            &parsed.request,
            &call_params,
            parsed.stream,
            &mut |delta| {
                if reset_pending.swap(false, Ordering::Acquire) {
                    call_index_by_id.clear();
                    call_name_by_id.clear();
                    call_args_emitted.clear();
                    next_call_idx = 0;
                }
                match delta {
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
                        if !delta.is_empty() {
                            call_args_emitted.insert(call_id.clone());
                        }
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
                }
            },
        );
        // A retried provider may return tool calls only in its final response.
        if reset_pending.load(Ordering::Acquire) {
            call_index_by_id.clear();
            call_name_by_id.clear();
            call_args_emitted.clear();
            next_call_idx = 0;
        }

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
                // For inline tool calls extracted at finalization (e.g. GLM/Qwen/MiniMax/DeepSeek/Mistral
                // XML/markup tool calls that were suppressed during text streaming), emit synthetic
                // `tool_call_delta` events before `completed` so native Apple/Android stream clients
                // receive and execute them identically to native provider tool calls.
                for tc in &resp.tool_calls {
                    if !call_args_emitted.contains(&tc.call_id) {
                        let idx = *call_index_by_id.entry(tc.call_id.clone()).or_insert_with(|| {
                            let i = next_call_idx;
                            next_call_idx += 1;
                            i
                        });
                        call_name_by_id.insert(tc.call_id.clone(), tc.name.clone());
                        call_args_emitted.insert(tc.call_id.clone());
                        let args_str = serde_json::to_string(&tc.arguments)
                            .unwrap_or_else(|_| "{}".to_string());
                        let _ = tx.send(json!({
                            "kind": "tool_call_delta",
                            "index": idx,
                            "call_id": tc.call_id,
                            "name": tc.name,
                            "arguments_delta": args_str,
                        }));
                    }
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
                    LlmError::Wire(_) | LlmError::Agent(_) => ("wire_error", Value::Null, false),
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
