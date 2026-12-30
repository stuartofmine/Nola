// SPDX-License-Identifier: AGPL-3.0-only
//! OpenAI Chat Completions wire adapter (`chat_completions`).
//!
//! Guarantees:
//! - Message 0 is the immutable frozen system prefix.
//! - Zero mid-conversation `system` or `developer` messages (tail reminders are `user`).
//! - Prior-turn reasoning is omitted from older turns; no retroactive `""` backfill.
//! - Supports both `delta.reasoning_content` and `delta.reasoning` (Qwen/DeepSeek/vLLM/Strata).
//! - Sends `stream_options: {"include_usage": true}` when streaming.
//! - Atomically discards truncated tool calls when `finish_reason == "length"`.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_types::{
    GenerationParams, HistoryMessage, MediaAttachment, ModelProtocol, ModelRouteConfig,
    ModelStopReason, ModelStreamDelta, ModelToolCall, NormalizedModelResponse,
    StructuredModelRequest, TokenUsage,
};
use serde_json::{json, Value};
use url::Url;

use crate::adapter::{
    audio_format_for_mime, finalize_response, format_tail_reminders, join_frozen_system_prefix,
    normalized_wire_reasoning_effort, parse_tool_arguments, BuiltHttpRequest, LlmError,
    ProtocolMediaLimits, ProviderWireAdapter,
};
use crate::streaming::{
    allows_tool_calls, bearer_headers, finalize_partial_tool_calls, for_each_sse_frame,
    normalized_media_mime, owned_str, resolve_v1_endpoint, str_field, validate_request_media,
    SseFrame, SseResponseAccumulator,
};

pub struct OpenAiChatAdapter;

fn append_paragraph(obj: &mut serde_json::Map<String, Value>, key: &str, text: &str) {
    let prev = obj.get(key).and_then(Value::as_str).unwrap_or("");
    let merged = if prev.is_empty() {
        text.to_string()
    } else {
        format!("{prev}\n\n{text}")
    };
    obj.insert(key.into(), Value::String(merged));
}

fn is_official_deepseek_host(route: &ModelRouteConfig) -> bool {
    let host = Url::parse(&route.endpoint)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default();
    host == "api.deepseek.com" || host.ends_with(".deepseek.com")
}

fn uses_thinking_type_object(route: &ModelRouteConfig, host: &str) -> bool {
    if is_official_deepseek_host(route) {
        return true;
    }
    let model = route.model.to_ascii_lowercase();
    let is_zhipu = host == "open.bigmodel.cn"
        || host.ends_with(".bigmodel.cn")
        || host == "api.z.ai"
        || host.ends_with(".z.ai");
    let is_volc = host.ends_with(".volces.com") || host == "volces.com";
    if is_zhipu || is_volc {
        return true;
    }
    model.contains("glm-4.5")
        || model.contains("glm-4.6")
        || model.contains("glm-4.7")
        || model.contains("glm-5")
        || model.contains("doubao-seed")
}

fn is_dashscope_host(host: &str) -> bool {
    host == "dashscope.aliyuncs.com"
        || host.ends_with(".dashscope.aliyuncs.com")
        || host == "dashscope-intl.aliyuncs.com"
        || host.ends_with(".dashscope-intl.aliyuncs.com")
}

fn extract_reasoning_details_text(obj: &Value) -> Option<String> {
    let arr = obj.get("reasoning_details").and_then(Value::as_array)?;
    let mut parts = Vec::new();
    for item in arr {
        if let Some(t) = str_field(item, "text")
            .or_else(|| str_field(item, "summary"))
            .filter(|s| !s.is_empty())
        {
            parts.push(t);
        }
    }
    (!parts.is_empty()).then(|| parts.join("\n"))
}

fn user_content_value(text: &str, media: &[MediaAttachment]) -> Value {
    if media.is_empty() {
        return Value::String(text.to_string());
    }
    let mut parts = Vec::new();
    if !text.is_empty() {
        parts.push(json!({"type": "text", "text": text}));
    }
    for att in media {
        let mime = normalized_media_mime(&att.mime_type);
        if let Some(audio_fmt) = audio_format_for_mime(&mime) {
            parts.push(json!({
                "type": "input_audio",
                "input_audio": {
                    "data": att.bytes_base64,
                    "format": audio_fmt
                }
            }));
        } else if mime == "application/pdf" {
            let data_url = format!("data:{mime};base64,{}", att.bytes_base64);
            parts.push(json!({
                "type": "file",
                "file": { "filename": att.filename, "file_data": data_url }
            }));
        } else {
            let data_url = format!("data:{mime};base64,{}", att.bytes_base64);
            parts.push(json!({
                "type": "image_url",
                "image_url": { "url": data_url }
            }));
        }
    }
    Value::Array(parts)
}

impl ProviderWireAdapter for OpenAiChatAdapter {
    fn protocol(&self) -> ModelProtocol {
        ModelProtocol::OpenAiChat
    }

    fn media_limits(&self) -> ProtocolMediaLimits {
        ProtocolMediaLimits::OPENAI_CHAT
    }

    fn build_request_with_params(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &GenerationParams,
        stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        validate_request_media(self.media_limits(), req, &route.capabilities)?;

        let mut messages: Vec<Value> = Vec::new();
        let system_text = join_frozen_system_prefix(req);
        if !system_text.is_empty() {
            messages.push(json!({
                "role": "system",
                "content": system_text
            }));
        }

        // Keep `reasoning_content` for every assistant step in the active turn (after the
        // last completed assistant final-answer message), even if mid-turn user guidance was
        // injected between tool calls, so DeepSeek-R1/V3.2 and Kimi-K2.5/Thinking never 400.
        let active_turn_start_idx = req
            .history
            .iter()
            .rposition(|m| matches!(m, HistoryMessage::Assistant { tool_calls, .. } if tool_calls.is_empty()))
            .map(|i| i + 1)
            .unwrap_or(0);
        let active_turn_has_reasoning = req.history[active_turn_start_idx..].iter().any(|m| {
            matches!(m, HistoryMessage::Assistant { reasoning: Some(r), .. } if !r.is_empty())
        });

        let mut buffered_tool_media: Vec<MediaAttachment> = Vec::new();
        for (idx, msg) in req.history.iter().enumerate() {
            if !matches!(msg, HistoryMessage::Tool { .. }) && !buffered_tool_media.is_empty() {
                messages.push(json!({
                    "role": "user",
                    "content": user_content_value("Attached media from tool outputs:", &buffered_tool_media),
                }));
                buffered_tool_media.clear();
            }
            match msg {
                HistoryMessage::User { content, media } => {
                    // Coalesce consecutive text-only user messages so strict alternating-role
                    // chat templates (Mistral, Gemma/Llama vLLM) never reject adjacent users.
                    let coalesced = media.is_empty()
                        && messages
                            .last_mut()
                            .and_then(Value::as_object_mut)
                            .filter(|prev| {
                                prev.get("role").and_then(Value::as_str) == Some("user")
                                    && prev.get("content").is_some_and(Value::is_string)
                            })
                            .map(|prev| {
                                if !content.is_empty() {
                                    append_paragraph(prev, "content", content);
                                }
                            })
                            .is_some();
                    if !coalesced {
                        messages.push(json!({
                            "role": "user",
                            "content": user_content_value(content, media),
                        }));
                    }
                }
                HistoryMessage::Assistant {
                    content,
                    reasoning,
                    tool_calls,
                    ..
                } => {
                    let in_active_turn = idx >= active_turn_start_idx;
                    let captured_reasoning = reasoning.as_deref().filter(|s| !s.is_empty());
                    let needs_tool_reasoning_field = in_active_turn
                        && !tool_calls.is_empty()
                        && (captured_reasoning.is_some()
                            || route.capabilities.reasoning
                            || active_turn_has_reasoning);
                    let reasoning_str = if in_active_turn {
                        captured_reasoning
                    } else {
                        None
                    };
                    // Coalesce consecutive text-only assistant messages (without tool_calls)
                    // so strict alternating-role endpoints (DeepSeek/Mistral/vLLM) never 400.
                    let coalesced = tool_calls.is_empty()
                        && messages
                            .last_mut()
                            .and_then(Value::as_object_mut)
                            .filter(|prev| {
                                prev.get("role").and_then(Value::as_str) == Some("assistant")
                                    && !prev.contains_key("tool_calls")
                            })
                            .map(|prev| {
                                if !content.is_empty() {
                                    append_paragraph(prev, "content", content);
                                }
                                if let Some(r) = reasoning_str {
                                    append_paragraph(prev, "reasoning_content", r);
                                }
                            })
                            .is_some();
                    if !coalesced {
                        let mut obj = serde_json::Map::new();
                        obj.insert("role".into(), Value::String("assistant".into()));
                        if content.is_empty() && !tool_calls.is_empty() {
                            obj.insert("content".into(), Value::Null);
                        } else {
                            obj.insert("content".into(), Value::String(content.clone()));
                        }
                        if needs_tool_reasoning_field {
                            obj.insert(
                                "reasoning_content".into(),
                                Value::String(reasoning_str.unwrap_or("").to_string()),
                            );
                        } else if let Some(r) = reasoning_str {
                            obj.insert("reasoning_content".into(), Value::String(r.to_string()));
                        }
                        if !tool_calls.is_empty() {
                            let calls: Vec<Value> = tool_calls
                                .iter()
                                .map(|tc| {
                                    json!({
                                        "id": tc.call_id,
                                        "type": "function",
                                        "function": {
                                            "name": tc.name,
                                            "arguments": serde_json::to_string(&tc.arguments).unwrap_or_else(|_| "{}".into())
                                        }
                                    })
                                })
                                .collect();
                            obj.insert("tool_calls".into(), Value::Array(calls));
                        }
                        messages.push(Value::Object(obj));
                    }
                }
                HistoryMessage::Tool {
                    call_id,
                    payload,
                    media,
                    ..
                } => {
                    messages.push(json!({
                        "role": "tool",
                        "tool_call_id": call_id,
                        "content": payload.to_model_string(),
                    }));
                    buffered_tool_media.extend(media.iter().cloned());
                }
            }
        }
        if !buffered_tool_media.is_empty() {
            messages.push(json!({
                "role": "user",
                "content": user_content_value("Attached media from tool outputs:", &buffered_tool_media),
            }));
        }

        if let Some(tail) = format_tail_reminders(&req.ephemeral_tail_reminders) {
            // Merge into a trailing `user` message to preserve strict role alternation
            // on OpenAI-compatible endpoints (Mistral, vLLM, llama.cpp Gemma/Qwen templates).
            let mut merged = false;
            if let Some(last) = messages.last_mut() {
                if last.get("role").and_then(Value::as_str) == Some("user") {
                    match last.get_mut("content") {
                        Some(Value::String(prev)) => {
                            if !prev.is_empty() {
                                prev.push_str("\n\n");
                            }
                            prev.push_str(&tail);
                            merged = true;
                        }
                        Some(Value::Array(parts)) => {
                            parts.push(json!({"type": "text", "text": tail}));
                            merged = true;
                        }
                        _ => {}
                    }
                }
            }
            if !merged {
                messages.push(json!({
                    "role": "user",
                    "content": tail
                }));
            }
        }

        let mut body = serde_json::Map::new();
        body.insert("model".into(), Value::String(route.model.clone()));
        body.insert("messages".into(), Value::Array(messages));
        let endpoint = Url::parse(&route.endpoint).ok();
        let host = endpoint.as_ref().and_then(Url::host_str).unwrap_or_default();
        let official_openai = host == "api.openai.com";
        let limit_field = match params.chat_output_token_field.or(route.capabilities.chat_output_token_field) {
            Some(nola_types::ChatTokenLimit::MaxCompletionTokens) => "max_completion_tokens",
            Some(nola_types::ChatTokenLimit::MaxTokens) => "max_tokens",
            None if official_openai => "max_completion_tokens",
            None => "max_tokens",
        };
        if params.enable_thinking == Some(false) && is_dashscope_host(host) {
            let model = route.model.to_ascii_lowercase();
            if ["qwen3", "qwen-3", "qwq"].iter().any(|name| model.contains(name)) {
                body.insert("enable_thinking".into(), json!(false));
            }
        }
        body.insert(limit_field.into(), json!(req.max_output_tokens));
        body.insert("stream".into(), Value::Bool(stream));
        if stream {
            body.insert("stream_options".into(), json!({"include_usage": true}));
        }
        if crate::adapter::allows_sampling(route) {
            if let Some(t) = route.temperature {
                body.insert("temperature".into(), json!(t));
            }
            if let Some(tp) = route.top_p {
                body.insert("top_p".into(), json!(tp));
            }
            if let Some(penalty) = params.presence_penalty {
                body.insert("presence_penalty".into(), json!(penalty));
            }
            if let Some(penalty) = params.frequency_penalty {
                body.insert("frequency_penalty".into(), json!(penalty));
            }
            if let Some(seed) = params.seed {
                body.insert("seed".into(), json!(seed));
            }
            if !official_openai && !is_official_deepseek_host(route) {
                if let Some(tk) = params.top_k.or(route.top_k) {
                    body.insert("top_k".into(), json!(tk));
                }
                if let Some(rp) = params.repetition_penalty {
                    body.insert("repetition_penalty".into(), json!(rp));
                }
            }
        }
        if !params.stop.is_empty() {
            body.insert("stop".into(), json!(params.stop));
        }
        let raw_effort = normalized_wire_reasoning_effort(route.reasoning_effort.as_deref());
        let wire_effort = raw_effort.and_then(|raw| match raw.to_ascii_lowercase().as_str() {
            "none" => Some("none"),
            "minimal" => Some("minimal"),
            "low" => Some("low"),
            "medium" => Some("medium"),
            "high" | "xhigh" | "max" | "ultra" => Some("high"),
            _ => None,
        });
        if official_openai
            && (route.model == "gpt-6"
                || route.model.starts_with("gpt-6-")
                || route.model.starts_with("gpt-6."))
            && wire_effort.is_none()
            && route.capabilities.tool_calls
            && !req.prefix_stable_tools.is_empty()
        {
            // This Chat route rejects function tools under the provider's default reasoning level.
            body.insert("reasoning_effort".into(), json!("none"));
        }
        if let Some(effort) = raw_effort {
            if uses_thinking_type_object(route, host) {
                if effort.eq_ignore_ascii_case("none") {
                    body.insert("thinking".into(), json!({"type": "disabled"}));
                } else if route.capabilities.reasoning {
                    body.insert("thinking".into(), json!({"type": "enabled"}));
                }
            } else if is_dashscope_host(host) {
                if effort.eq_ignore_ascii_case("none") {
                    body.insert("enable_thinking".into(), json!(false));
                } else if route.capabilities.reasoning {
                    body.insert("enable_thinking".into(), json!(true));
                }
            } else if route.capabilities.reasoning {
                if let Some(mapped) = wire_effort {
                    body.insert("reasoning_effort".into(), Value::String(mapped.to_string()));
                }
            }
        }
        if official_openai {
            if let Some(cache_key) = route.prompt_cache_key.as_deref().filter(|s| !s.is_empty()) {
                body.insert("prompt_cache_key".into(), Value::String(cache_key.to_string()));
            }
        }
        if route.capabilities.tool_calls && !req.prefix_stable_tools.is_empty() {
            let tools: Vec<Value> = req
                .prefix_stable_tools
                .iter()
                .map(|t| {
                    json!({
                        "type": "function",
                        "function": {
                            "name": t.name,
                            "description": t.description,
                            "parameters": crate::streaming::sanitize_tool_parameters(&t.parameters),
                        }
                    })
                })
                .collect();
            body.insert("tools".into(), Value::Array(tools));
            crate::adapter::apply_tool_choice(&mut body, params, route.protocol);
        }
        if let Some(schema) = &req.json_schema {
            body.insert(
                "response_format".into(),
                json!({
                    "type": "json_schema",
                    "json_schema": {
                        "name": "nola_structured_output",
                        "strict": true,
                        "schema": schema
                    }
                }),
            );
        }

        Ok(BuiltHttpRequest {
            url: resolve_v1_endpoint(&route.endpoint, "/chat/completions"),
            headers: bearer_headers(&route.api_key),
            body: Value::Object(body),
        })
    }

    fn decode_response(
        &self,
        _route: &ModelRouteConfig,
        body: &Value,
    ) -> Result<NormalizedModelResponse, LlmError> {
        let choice = body
            .get("choices")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .ok_or_else(|| LlmError::Wire("chat completion response missing choices[0]".into()))?;
        let msg = choice
            .get("message")
            .ok_or_else(|| LlmError::Wire("chat completion choice missing message".into()))?;

        let content = str_field(msg, "content").unwrap_or("").to_string();
        let reasoning = str_field(msg, "reasoning_content")
            .or_else(|| str_field(msg, "reasoning"))
            .map(ToString::to_string)
            .or_else(|| extract_reasoning_details_text(msg));
        let stop_reason = map_finish_reason(str_field(choice, "finish_reason").unwrap_or("stop"));

        let mut tool_calls = Vec::new();
        if allows_tool_calls(stop_reason) {
            if let Some(arr) = msg.get("tool_calls").and_then(Value::as_array) {
                for (i, tc) in arr.iter().enumerate() {
                    let call_id = owned_str(tc, "id").unwrap_or_else(|| format!("call_{i}"));
                    let func = tc.get("function").unwrap_or(&Value::Null);
                    let name = str_field(func, "name").unwrap_or("").to_string();
                    let raw_args = str_field(func, "arguments").unwrap_or("{}");
                    if !name.is_empty() {
                        tool_calls.push(ModelToolCall {
                            call_id,
                            name,
                            arguments: parse_tool_arguments(raw_args),
                        });
                    }
                }
            }
        }

        Ok(finalize_response(
            owned_str(body, "id"),
            owned_str(body, "model"),
            content,
            reasoning,
            tool_calls,
            stop_reason,
            parse_openai_usage(body.get("usage")),
            None,
        ))
    }

    fn parse_sse_stream_cancellable(
        &self,
        _route: &ModelRouteConfig,
        reader: &mut dyn BufRead,
        cancel: Option<Arc<AtomicBool>>,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let mut acc = SseResponseAccumulator::new();
        let mut partial_calls: BTreeMap<usize, (String, String, String)> = BTreeMap::new();

        for_each_sse_frame(reader, cancel, |frame| {
            let chunk = match frame {
                SseFrame::Done => {
                    acc.saw_terminal = true;
                    return Ok(());
                }
                SseFrame::Json { payload, .. } => payload,
            };
            if let Some(err) = chunk.get("error").filter(|v| !v.is_null()) {
                let code_num = err.get("code").and_then(Value::as_u64)
                    .or_else(|| err.get("status").and_then(Value::as_u64))
                    .and_then(|n| u16::try_from(n).ok());
                let code_str = err.get("code").and_then(Value::as_str)
                    .or_else(|| err.get("type").and_then(Value::as_str))
                    .unwrap_or("");
                let mapped_status = code_num.filter(|s| matches!(*s, 408 | 429 | 500 | 502 | 503 | 504 | 529))
                    .or_else(|| match code_str {
                        "rate_limit_exceeded" | "too_many_requests" => Some(429),
                        "server_error" => Some(500),
                        "overloaded" | "service_unavailable" => Some(503),
                        _ => None,
                    });
                if let Some(status) = mapped_status {
                    return Err(LlmError::Status { status, body: err.to_string() });
                }
                return Err(LlmError::Wire(format!("chat SSE error frame: {err}")));
            }
            acc.set_id_if_none(str_field(&chunk, "id"));
            acc.set_model_if_none(str_field(&chunk, "model"));
            if let Some(u) = chunk.get("usage").filter(|v| v.is_object()) {
                acc.usage = parse_openai_usage(Some(u));
            }
            let Some(choice) = chunk
                .get("choices")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
            else {
                return Ok(());
            };
            if let Some(fr) = str_field(choice, "finish_reason").filter(|s| !s.trim().is_empty()) {
                acc.stop_reason = map_finish_reason(fr);
                acc.saw_terminal = true;
            }
            let Some(delta) = choice.get("delta") else {
                return Ok(());
            };
            // A single chunk may close reasoning and start the answer.
            if let Some(r) = str_field(delta, "reasoning_content")
                .or_else(|| str_field(delta, "reasoning"))
            {
                acc.push_reasoning(r, on_delta)?;
            } else if let Some(rd) = extract_reasoning_details_text(delta) {
                acc.push_reasoning(&rd, on_delta)?;
            }
            if let Some(text) = str_field(delta, "content") {
                acc.push_text(text, on_delta)?;
            }
            if let Some(calls) = delta.get("tool_calls").and_then(Value::as_array) {
                for (pos, tc) in calls.iter().enumerate() {
                    let idx = tc
                        .get("index")
                        .and_then(Value::as_u64)
                        .map(|n| n as usize)
                        .unwrap_or(pos);
                    let entry = partial_calls
                        .entry(idx)
                        .or_insert_with(|| (format!("call_{idx}"), String::new(), String::new()));
                    if let Some(id) = str_field(tc, "id").filter(|s| !s.is_empty()) {
                        entry.0 = id.to_string();
                    }
                    if let Some(func) = tc.get("function") {
                        if let Some(name) = str_field(func, "name").filter(|s| !s.is_empty()) {
                            let was_empty = entry.1.is_empty();
                            entry.1.push_str(name);
                            if was_empty {
                                on_delta(ModelStreamDelta::ToolCallStart {
                                    call_id: entry.0.clone(),
                                    name: entry.1.clone(),
                                });
                            }
                        }
                        if let Some(args_delta) =
                            str_field(func, "arguments").filter(|s| !s.is_empty())
                        {
                            entry.2.push_str(args_delta);
                            on_delta(ModelStreamDelta::ToolCallArgsDelta {
                                call_id: entry.0.clone(),
                                delta: args_delta.to_string(),
                            });
                        }
                    }
                }
            }
            Ok(())
        })?;

        acc.require_terminal(
            "chat SSE stream ended prematurely without finish_reason or [DONE]",
        )?;
        let tool_calls =
            finalize_partial_tool_calls(acc.stop_reason, partial_calls.into_values())?;
        acc.flush_text(on_delta)?;
        Ok(acc.finalize(tool_calls, None))
    }
}

fn map_finish_reason(raw: &str) -> ModelStopReason {
    match raw {
        "length" => ModelStopReason::OutputLimit,
        "tool_calls" | "function_call" => ModelStopReason::ToolCalls,
        "content_filter" => ModelStopReason::ContentFilter,
        _ => ModelStopReason::Stop,
    }
}

pub(crate) fn parse_openai_usage(v: Option<&Value>) -> TokenUsage {
    let Some(u) = v else {
        return TokenUsage::default();
    };
    let input_tokens = u
        .get("prompt_tokens")
        .or_else(|| u.get("input_tokens"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let output_tokens = u
        .get("completion_tokens")
        .or_else(|| u.get("output_tokens"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let cache_read_tokens = u
        .get("prompt_tokens_details")
        .or_else(|| u.get("input_tokens_details"))
        .and_then(|d| d.get("cached_tokens"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    let reasoning_tokens = u
        .get("completion_tokens_details")
        .or_else(|| u.get("output_tokens_details"))
        .and_then(|d| d.get("reasoning_tokens"))
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    TokenUsage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens: 0,
        reasoning_tokens,
        usage_reported: true,
    }
}
