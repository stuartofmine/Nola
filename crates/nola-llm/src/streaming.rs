// SPDX-License-Identifier: AGPL-3.0-only
//! Crate-internal shared wire request, JSON extraction, response finalization,
//! and SSE streaming accumulation helpers used across all 5 provider adapters.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_types::{
    ModelCapabilities, ModelProtocol, ModelStopReason, ModelStreamDelta, ModelToolCall,
    NormalizedModelResponse, ProviderContinuation, StructuredModelRequest, TokenUsage,
};
use serde_json::Value;

use crate::adapter::{
    collect_request_media, parse_tool_arguments, LlmError, ProtocolMediaLimits, ResponseTextMode,
};
use crate::sse::{ReasoningProgressGuard, SseReader};

/// The error a provider reports inside an answer that began with HTTP 200, as gateways do. It counts
/// like the same error with a status of its own, so a rate limit or an overload is tried again.
pub(crate) fn reported_error(payload: &Value) -> Option<LlmError> {
    let error = [payload.get("error"), payload.pointer("/response/error")].into_iter().flatten().find(|e| !e.is_null())
        .or_else(|| matches!(str_field(payload, "type"), Some("error" | "response.failed")).then_some(payload))?;
    let number = |key: &str| error.get(key).and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()))
        .and_then(|code| u16::try_from(code).ok()).filter(|code| (400..600).contains(code));
    let named = || ["code", "type", "status"].iter().filter_map(|key| str_field(error, key)).find_map(|name| Some(match name.to_ascii_lowercase().as_str() {
        "rate_limit_exceeded" | "rate_limit_error" | "too_many_requests" | "insufficient_quota" | "resource_exhausted" => 429,
        "overloaded_error" | "overloaded" | "engine_overloaded" => 529,
        "server_error" | "service_unavailable" | "unavailable" | "api_connection_error" | "internal_error" => 503,
        "api_error" | "internal_server_error" | "internal" => 500,
        "timeout" | "request_timeout" | "deadline_exceeded" => 504,
        "authentication_error" | "invalid_api_key" | "unauthenticated" => 401,
        "permission_error" | "permission_denied" => 403,
        "context_length_exceeded" => 400,
        _ => return None,
    }));
    let body = serde_json::json!({"error": error}).to_string();
    Some(match number("status").or_else(|| number("code")).or_else(named) {
        Some(status) => LlmError::Status { status, body },
        None => LlmError::Wire(body),
    })
}

pub(crate) fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

pub(crate) fn owned_str(v: &Value, key: &str) -> Option<String> {
    str_field(v, key).map(ToString::to_string)
}

pub(crate) fn u64_field(v: &Value, key: &str) -> u64 {
    v.get(key).and_then(Value::as_u64).unwrap_or(0)
}

pub(crate) fn non_empty_string(s: String) -> Option<String> {
    (!s.is_empty()).then_some(s)
}

pub(crate) fn allows_tool_calls(stop_reason: ModelStopReason) -> bool {
    !matches!(
        stop_reason,
        ModelStopReason::OutputLimit | ModelStopReason::ContentFilter
    )
}

pub(crate) fn resolve_v1_endpoint(base: &str, suffix: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with(suffix) {
        return trimmed.to_string();
    }
    if let Ok(parsed) = url::Url::parse(trimmed) {
        let path = parsed.path().trim_matches('/');
        if path.is_empty() {
            return format!("{trimmed}/v1{suffix}");
        }
        return format!("{trimmed}{suffix}");
    }
    if trimmed.ends_with("/v1") {
        format!("{trimmed}{suffix}")
    } else {
        format!("{trimmed}/v1{suffix}")
    }
}

/// Resolve Anthropic Messages endpoints, preserving `/v1` for third-party sub-path gateways
/// (e.g. `https://api.minimaxi.com/anthropic` -> `.../anthropic/v1/messages`,
/// `https://open.bigmodel.cn/api/anthropic` -> `.../api/anthropic/v1/messages`,
/// `https://dashscope.aliyuncs.com/apps/anthropic` -> `.../apps/anthropic/v1/messages`).
pub(crate) fn resolve_anthropic_endpoint(base: &str, suffix: &str) -> String {
    let trimmed = base.trim().trim_end_matches('/');
    if trimmed.ends_with(suffix) {
        return trimmed.to_string();
    }
    if trimmed.ends_with("/v1") {
        format!("{trimmed}{suffix}")
    } else {
        format!("{trimmed}/v1{suffix}")
    }
}

/// Remove internal Nola-only JSON schema extension keys (e.g. `x-nola-read-only`)
/// recursively so strict provider JSON Schema validators never reject tool definitions.
pub(crate) fn sanitize_tool_parameters(schema: &Value) -> Value {
    fn strip_nola_extension_keys(val: &mut Value) {
        match val {
            Value::Object(map) => {
                map.retain(|k, _| !k.starts_with("x-nola-"));
                for v in map.values_mut() {
                    strip_nola_extension_keys(v);
                }
            }
            Value::Array(arr) => {
                for v in arr.iter_mut() {
                    strip_nola_extension_keys(v);
                }
            }
            _ => {}
        }
    }
    let mut cleaned = schema.clone();
    strip_nola_extension_keys(&mut cleaned);
    cleaned
}

pub(crate) fn normalized_media_mime(mime: &str) -> String {
    let lower = mime.trim().to_ascii_lowercase();
    if lower == "image/jpg" {
        "image/jpeg".to_string()
    } else {
        lower
    }
}

pub(crate) fn validate_request_media(
    limits: ProtocolMediaLimits,
    req: &StructuredModelRequest,
    caps: &ModelCapabilities,
) -> Result<(), LlmError> {
    let all_media = collect_request_media(req);
    limits.validate_all(&all_media, caps)
}

pub(crate) fn json_headers(
    extra: &[(&str, &str)],
    auth: Option<(&str, String)>,
) -> BTreeMap<String, String> {
    let mut headers = BTreeMap::new();
    headers.insert("content-type".into(), "application/json".into());
    for (k, v) in extra {
        headers.insert((*k).into(), (*v).into());
    }
    if let Some((k, v)) = auth {
        headers.insert(k.into(), v);
    }
    headers
}

pub(crate) fn bearer_headers(api_key: &str) -> BTreeMap<String, String> {
    let trimmed = api_key.trim();
    let auth = (!trimmed.is_empty()).then(|| ("authorization", format!("Bearer {trimmed}")));
    json_headers(&[], auth)
}

pub(crate) fn strip_json_keys(val: &mut Value, keys: &[&str]) {
    match val {
        Value::Object(map) => {
            for k in keys {
                map.remove(*k);
            }
            for v in map.values_mut() {
                strip_json_keys(v, keys);
            }
        }
        Value::Array(arr) => {
            for v in arr.iter_mut() {
                strip_json_keys(v, keys);
            }
        }
        _ => {}
    }
}

pub(crate) fn build_continuation(
    protocol: ModelProtocol,
    model: &str,
    response_id: Option<&str>,
    items: Vec<Value>,
    stop_reason: ModelStopReason,
) -> Option<ProviderContinuation> {
    if items.is_empty() || !allows_tool_calls(stop_reason) {
        None
    } else {
        Some(ProviderContinuation {
            protocol,
            model: model.to_string(),
            response_id: response_id.map(ToString::to_string),
            items,
        })
    }
}

pub(crate) fn finalize_partial_tool_calls(
    stop_reason: ModelStopReason,
    partials: impl IntoIterator<Item = (String, String, String)>,
) -> Result<Vec<ModelToolCall>, LlmError> {
    let mut tool_calls = Vec::new();
    if allows_tool_calls(stop_reason) {
        for (call_id, name, raw_args) in partials {
            if !name.is_empty() {
                tool_calls.push(ModelToolCall {
                    call_id,
                    name,
                    arguments: parse_tool_arguments(&raw_args),
                });
            }
        }
    }
    Ok(tool_calls)
}

pub(crate) enum SseFrame {
    Done,
    Json { event: Option<String>, payload: Value },
}

pub(crate) fn for_each_sse_frame(
    reader: &mut dyn BufRead,
    cancel: Option<Arc<AtomicBool>>,
    handler: impl FnMut(SseFrame) -> Result<(), LlmError>,
) -> Result<(), LlmError> {
    read_sse_frames(reader, cancel, false, handler)
}

pub(crate) fn read_sse_frames(
    reader: &mut dyn BufRead,
    cancel: Option<Arc<AtomicBool>>,
    require_separator: bool,
    mut handler: impl FnMut(SseFrame) -> Result<(), LlmError>,
) -> Result<(), LlmError> {
    let mut sse = SseReader::new(reader).with_cancel(cancel);
    while let Some(ev) = sse.read_event(require_separator)? {
        let trimmed = ev.data.trim();
        if trimmed.is_empty() {
            continue;
        }
        // The reply ends with its last event. Some gateways keep the connection open after it.
        if trimmed == "[DONE]" {
            return handler(SseFrame::Done);
        }
        let payload: Value = serde_json::from_str(trimmed)?;
        let last = matches!(
            payload.get("type").and_then(Value::as_str),
            Some("message_stop" | "response.completed" | "response.incomplete" | "response.failed")
        );
        handler(SseFrame::Json {
            event: ev.event,
            payload,
        })?;
        if last {
            return Ok(());
        }
    }
    Ok(())
}

pub(crate) struct SseResponseAccumulator {
    pub response_id: Option<String>,
    pub response_model: Option<String>,
    pub content: String,
    pub reasoning: String,
    pub stop_reason: ModelStopReason,
    pub usage: TokenUsage,
    pub saw_terminal: bool,
    text_mode: ResponseTextMode,
    reasoning_guard: ReasoningProgressGuard,
    tool_call_filter: crate::adapter::InlineToolCallStreamFilter,
}

impl SseResponseAccumulator {
    pub(crate) fn new() -> Self {
        Self::with_text_mode(ResponseTextMode::Inline)
    }

    pub(crate) fn with_text_mode(text_mode: ResponseTextMode) -> Self {
        Self {
            text_mode,
            response_id: None,
            response_model: None,
            content: String::new(),
            reasoning: String::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            saw_terminal: false,
            reasoning_guard: ReasoningProgressGuard::new(),
            tool_call_filter: crate::adapter::InlineToolCallStreamFilter::new(),
        }
    }

    pub(crate) fn set_id_if_none(&mut self, id: Option<&str>) {
        if self.response_id.is_none() {
            self.response_id = id.map(ToString::to_string);
        }
    }

    pub(crate) fn set_model_if_none(&mut self, model: Option<&str>) {
        if self.response_model.is_none() {
            self.response_model = model.map(ToString::to_string);
        }
    }

    pub(crate) fn push_text(
        &mut self,
        text: &str,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<(), LlmError> {
        if !text.is_empty() {
            self.content.push_str(text);
            if self.text_mode == ResponseTextMode::Structured {
                on_delta(ModelStreamDelta::Text(text.to_owned()));
                return Ok(());
            }
            for seg in self.tool_call_filter.push_segments(text) {
                match seg {
                    crate::adapter::InlineStreamSegment::Text(t) if !t.is_empty() => {
                        on_delta(ModelStreamDelta::Text(t));
                    }
                    crate::adapter::InlineStreamSegment::Reasoning(r) if !r.is_empty() => {
                        self.reasoning_guard.observe_reasoning(&r)?;
                        on_delta(ModelStreamDelta::Reasoning(r));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub(crate) fn push_reasoning(
        &mut self,
        text: &str,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<(), LlmError> {
        if !text.is_empty() {
            self.reasoning_guard.observe_reasoning(text)?;
            self.reasoning.push_str(text);
            on_delta(ModelStreamDelta::Reasoning(text.to_string()));
        }
        Ok(())
    }

    pub(crate) fn require_terminal(&self, err_msg: &str) -> Result<(), LlmError> {
        if !self.saw_terminal {
            return Err(LlmError::Wire(err_msg.into()));
        }
        Ok(())
    }

    pub(crate) fn flush_text(
        &mut self,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<(), LlmError> {
        for seg in self.tool_call_filter.finish_segments() {
            match seg {
                crate::adapter::InlineStreamSegment::Text(t) if !t.is_empty() => {
                    on_delta(ModelStreamDelta::Text(t));
                }
                crate::adapter::InlineStreamSegment::Reasoning(r) if !r.is_empty() => {
                    self.reasoning_guard.observe_reasoning(&r)?;
                    on_delta(ModelStreamDelta::Reasoning(r));
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub(crate) fn finalize(
        self,
        tool_calls: Vec<ModelToolCall>,
        continuation: Option<ProviderContinuation>,
    ) -> NormalizedModelResponse {
        self.text_mode.finalize(NormalizedModelResponse {
            response_id: self.response_id,
            response_model: self.response_model,
            content: self.content,
            reasoning: non_empty_string(self.reasoning),
            tool_calls,
            stop_reason: self.stop_reason,
            usage: self.usage,
            continuation,
        })
    }
}
