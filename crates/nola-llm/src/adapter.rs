// SPDX-License-Identifier: AGPL-3.0-only
//! Shared `ProviderWireAdapter` trait, per-protocol media validation,
//! tail-reminder formatting, inline tool/thinking parsing, and atomic response finalization.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_types::{
    GenerationParams, MediaAttachment, ModelCapabilities, ModelProtocol, ModelRouteConfig,
    ModelStopReason, ModelStreamDelta, ModelToolCall, NormalizedModelResponse,
    ProviderContinuation, RuntimeReminder, StructuredModelRequest, TokenUsage,
};
use serde_json::{json, Value};
use thiserror::Error;

use crate::anthropic::AnthropicMessagesAdapter;
use crate::antigravity_acp::AntigravityAcpAdapter;
use crate::gemini::GeminiAdapter;
use crate::openai_chat::OpenAiChatAdapter;
use crate::openai_responses::OpenAiResponsesAdapter;
use crate::siwc::SiwcResponsesAdapter;
use crate::streaming::allows_tool_calls;

#[derive(Debug, Error)]
pub enum LlmError {
    #[error("http error: {0}")]
    Http(String),
    #[error("provider returned status {status}: {body}")]
    Status { status: u16, body: String },
    #[error("wire protocol error: {0}")]
    Wire(String),
    /// Another agent program did the turn and failed, in its own words.
    #[error("{0}")]
    Agent(String),
    #[error("media policy error: {0}")]
    Media(String),
    #[error("request cancelled")]
    Cancelled,
    #[error("model entered repetitive reasoning loop")]
    RepetitiveReasoning,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

fn truncate_chars_with_ellipsis(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() { format!("{head}…") } else { head }
}

fn collapse_whitespace(s: &str) -> String { s.split_whitespace().collect::<Vec<_>>().join(" ") }

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start_tag = lower.find("<title")?;
    let after_open = lower[start_tag..].find('>')? + start_tag + 1;
    let end_tag = lower[after_open..].find("</title>")? + after_open;
    let title = collapse_whitespace(&html[after_open..end_tag]);
    (!title.is_empty()).then_some(title)
}

fn strip_html_tags(html: &str) -> String {
    let (mut out, mut in_tag, mut in_script_or_style, mut i) = (String::with_capacity(html.len().min(512)), false, false, 0usize);
    let (lower, bytes) = (html.to_ascii_lowercase(), html.as_bytes());
    while i < bytes.len() && out.len() < 1024 {
        if !in_tag && bytes[i] == b'<' {
            if lower[i..].starts_with("<script") || lower[i..].starts_with("<style") { in_script_or_style = true; }
            else if lower[i..].starts_with("</script") || lower[i..].starts_with("</style") { in_script_or_style = false; }
            in_tag = true;
            out.push(' ');
            i += 1;
        } else if in_tag {
            if bytes[i] == b'>' { in_tag = false; }
            i += 1;
        } else if !in_script_or_style {
            let Some(ch) = html[i..].chars().next() else { break };
            out.push(ch);
            i += ch.len_utf8();
        } else {
            i += 1;
        }
    }
    collapse_whitespace(&out)
}

/// Extract a concise, human-readable provider error message from raw JSON, HTML, or plain-text bodies.
pub fn extract_provider_error_message(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() { return String::new(); }

    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        let root = val.as_array().and_then(|arr| arr.first()).unwrap_or(&val);
        let msg = [
            "/error/message", "/error/error/message", "/message", "/detail", "/error", "/error/details/0/message",
        ].iter().find_map(|ptr| root.pointer(ptr).and_then(Value::as_str))
            .map(collapse_whitespace).filter(|s| !s.is_empty());
        let code = ["/error/code", "/error/type", "/error/status"]
            .iter().find_map(|ptr| root.pointer(ptr).and_then(Value::as_str))
            .map(str::trim).filter(|s| !s.is_empty());
        if let Some(m) = msg {
            let formatted = match code {
                Some(c) if !m.to_ascii_lowercase().contains(&c.to_ascii_lowercase()) => format!("{m} [{c}]"),
                _ => m,
            };
            return truncate_chars_with_ellipsis(&formatted, 240);
        }
    }

    let head_lower: String = trimmed.chars().take(256).collect::<String>().to_ascii_lowercase();
    if ["<!doctype html", "<html", "<head", "<body", "<title>"].iter().any(|t| head_lower.contains(t)) {
        if let Some(title) = extract_html_title(trimmed) { return truncate_chars_with_ellipsis(&title, 180); }
        let stripped = strip_html_tags(trimmed);
        return if !stripped.is_empty() { truncate_chars_with_ellipsis(&stripped, 180) } else { "gateway returned an HTML error page".into() };
    }
    truncate_chars_with_ellipsis(&collapse_whitespace(trimmed), 240)
}

/// Format an `LlmError` into a clean, actionable user-facing message (no raw JSON/HTML dumps).
pub fn format_user_friendly_llm_error(err: &LlmError) -> String {
    match err {
        LlmError::Status { status, body } => {
            let detail = extract_provider_error_message(body);
            let detail = detail.trim_end_matches('.');
            let with_detail = |prefix: &str, hint: &str| {
                if detail.is_empty() { format!("{prefix} (HTTP {status}). {hint}") }
                else { format!("{prefix} (HTTP {status}): {detail}. {hint}") }
            };
            match *status {
                401 => with_detail("Authentication failed", "Check your API key or sign-in credentials."),
                403 => with_detail("Access denied", "Verify API key permissions, billing, or account/region access."),
                404 => with_detail("Model or endpoint not found", "Check the configured model ID and provider base URL."),
                408 => with_detail("Provider request timed out", "Please retry or check network connectivity."),
                429 => with_detail("Rate limit or quota exceeded", "Wait a moment before retrying, or check your provider quota/plan."),
                500 | 502 | 503 | 504 | 529 => with_detail("Provider service temporarily unavailable", "This is an upstream outage or overload — please retry shortly."),
                _ if detail.is_empty() => format!("Provider returned HTTP {status}."),
                _ => format!("Provider returned HTTP {status}: {detail}"),
            }
        }
        LlmError::Http(msg) => {
            let clean = truncate_chars_with_ellipsis(&collapse_whitespace(msg), 240);
            let lower = clean.to_ascii_lowercase();
            if lower.contains("timed out") || lower.contains("timeout") {
                format!("Network request timed out: {clean}. Check your connection or provider latency.")
            } else if lower.contains("dns") || lower.contains("failed to lookup") || lower.contains("connect") {
                format!("Could not connect to model provider: {clean}. Check network, proxy, and endpoint URL.")
            } else {
                format!("Network error: {clean}")
            }
        }
        LlmError::Cancelled => "Request cancelled.".into(),
        LlmError::RepetitiveReasoning => "Model entered a repetitive reasoning loop and was stopped.".into(),
        LlmError::Wire(m) => format!("Provider stream error: {}", extract_provider_error_message(m)),
        LlmError::Agent(m) => extract_provider_error_message(m),
        LlmError::Media(m) => format!("Media attachment error: {m}"),
        LlmError::Io(e) => format!("Stream I/O error: {e}"),
        LlmError::Json(e) => format!("Invalid JSON response from provider: {e}"),
    }
}

impl LlmError {
    pub fn user_friendly_message(&self) -> String { format_user_friendly_llm_error(self) }
}

fn is_context_overflow_body(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    [
        "context_length_exceeded", "context length", "maximum context", "too many tokens",
        "token limit", "prompt is too long", "input is too long", "payload too large",
    ].iter().any(|p| lower.contains(p))
}

// A streaming provider or external CLI can return the provider's error
// envelope without an HTTP status. Only trust an explicit protocol field.
fn is_invalid_request_envelope(body: &str) -> bool {
    body.trim_start().starts_with('{') && serde_json::from_str::<Value>(body)
        .is_ok_and(|value| value.pointer("/error/type").and_then(Value::as_str) == Some("invalid_request_error"))
}

impl From<&LlmError> for nola_types::CanonicalError {
    fn from(err: &LlmError) -> Self {
        use nola_types::{CanonicalError, ErrorCategory, RecoveryAction};
        let (code, category, http_status, retryable, action, with_debug) = match err {
            LlmError::Status { status, body } if matches!(*status, 400 | 413 | 422) && is_context_overflow_body(body) =>
                ("context_overflow", ErrorCategory::Validation, Some(*status), false, RecoveryAction::CompactAndRetry, true),
            LlmError::Status { status, .. } => match *status {
                401 => ("unauthorized", ErrorCategory::Auth, Some(401), false, RecoveryAction::Reauthenticate, true),
                403 => ("forbidden", ErrorCategory::Auth, Some(403), false, RecoveryAction::Reauthenticate, true),
                404 => ("model_not_found", ErrorCategory::NotFound, Some(404), false, RecoveryAction::ConfigureModel, true),
                408 => ("network_timeout", ErrorCategory::Network, Some(408), true, RecoveryAction::Retry, true),
                429 => ("rate_limited", ErrorCategory::RateLimit, Some(429), true, RecoveryAction::WaitAndRetry, true),
                500..=599 => ("upstream_error", ErrorCategory::Upstream, Some(*status), true, RecoveryAction::Retry, true),
                400..=499 => ("invalid_request", ErrorCategory::Validation, Some(*status), false, RecoveryAction::EditAndRetry, true),
                _ => ("upstream_error", ErrorCategory::Upstream, Some(*status), false, RecoveryAction::Retry, true),
            },
            LlmError::Http(msg) => {
                let lower = msg.to_ascii_lowercase();
                let (c, s) = if lower.contains("timed out") || lower.contains("timeout") { ("network_timeout", 504) } else { ("network_error", 503) };
                (c, ErrorCategory::Network, Some(s), true, RecoveryAction::CheckNetwork, true)
            }
            LlmError::Cancelled => ("cancelled", ErrorCategory::Cancelled, None, false, RecoveryAction::None, false),
            LlmError::RepetitiveReasoning => ("repetitive_reasoning", ErrorCategory::Upstream, None, false, RecoveryAction::EditAndRetry, true),
            LlmError::Wire(body) if is_invalid_request_envelope(body) =>
                ("invalid_request", ErrorCategory::Validation, None, false, RecoveryAction::EditAndRetry, true),
            LlmError::Wire(_) => ("upstream_wire_error", ErrorCategory::Upstream, None, true, RecoveryAction::Retry, true),
            LlmError::Agent(_) => ("agent_failed", ErrorCategory::Upstream, None, true, RecoveryAction::Retry, true),
            LlmError::Media(_) => ("invalid_media", ErrorCategory::Validation, None, false, RecoveryAction::EditAndRetry, true),
            LlmError::Io(_) => ("network_io_error", ErrorCategory::Network, None, true, RecoveryAction::CheckNetwork, true),
            LlmError::Json(_) => ("upstream_invalid_json", ErrorCategory::Upstream, None, true, RecoveryAction::Retry, true),
        };
        let mut e = CanonicalError::new(code, category, err.user_friendly_message())
            .with_retryable(retryable)
            .with_recovery_action(action);
        if let Some(status) = http_status { e = e.with_http_status(status); }
        if with_debug { e = e.with_debug_detail(err.to_string()); }
        e
    }
}

impl From<LlmError> for nola_types::CanonicalError {
    fn from(err: LlmError) -> Self { Self::from(&err) }
}

pub(crate) fn allows_sampling(route: &ModelRouteConfig) -> bool {
    let caps = &route.capabilities;
    caps.sampling_parameters && (!caps.sampling_requires_no_reasoning || !caps.reasoning
        || normalized_wire_reasoning_effort(route.reasoning_effort.as_deref()).is_some_and(|e| e == "none"))
}

/// Normalize a route's `reasoning_effort` for wire transmission.
pub fn normalized_wire_reasoning_effort(raw: Option<&str>) -> Option<&str> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || ["auto", "automatic", "default"].iter().any(|k| trimmed.eq_ignore_ascii_case(k))
    {
        None
    } else {
        Some(trimmed)
    }
}

/// Maps a supported audio MIME type to its canonical OpenAI `input_audio.format` token.
pub fn audio_format_for_mime(mime: &str) -> Option<&'static str> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "audio/wav" | "audio/x-wav" => Some("wav"),
        "audio/mp3" | "audio/mpeg" => Some("mp3"),
        "audio/ogg" => Some("ogg"),
        "audio/flac" => Some("flac"),
        "audio/m4a" => Some("m4a"),
        "audio/aac" => Some("aac"),
        _ => None,
    }
}

pub fn is_supported_audio_mime(mime: &str) -> bool { audio_format_for_mime(mime).is_some() }

#[derive(Debug, Clone)]
pub struct BuiltHttpRequest {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolMediaLimits {
    pub max_bytes_per_item: usize,
    pub max_items_per_request: usize,
    pub supports_audio: bool,
    pub supports_video: bool,
}

pub fn is_supported_video_mime(mime: &str) -> bool {
    matches!(
        mime.trim().to_ascii_lowercase().as_str(),
        "video/mp4" | "video/webm" | "video/quicktime"
    )
}

impl ProtocolMediaLimits {
    pub const ANTHROPIC: Self = Self { max_bytes_per_item: 5 * 1024 * 1024, max_items_per_request: 80, supports_audio: false, supports_video: false };
    pub const OPENAI: Self = Self { max_bytes_per_item: 20 * 1024 * 1024, max_items_per_request: 80, supports_audio: false, supports_video: false };
    pub const OPENAI_CHAT: Self = Self { max_bytes_per_item: 20 * 1024 * 1024, max_items_per_request: 80, supports_audio: true, supports_video: false };
    pub const GEMINI: Self = Self { max_bytes_per_item: 20 * 1024 * 1024, max_items_per_request: 80, supports_audio: true, supports_video: true };

    pub fn validate_all(&self, attachments: &[&MediaAttachment], caps: &ModelCapabilities) -> Result<(), LlmError> {
        if attachments.len() > self.max_items_per_request {
            return Err(LlmError::Media(format!("media attachment count {} exceeds protocol cap {}", attachments.len(), self.max_items_per_request)));
        }
        for att in attachments {
            let mime = att.mime_type.trim().to_ascii_lowercase();
            let is_image = matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp");
            let is_pdf = mime == "application/pdf";
            let is_audio = is_supported_audio_mime(&mime);
            let is_video = is_supported_video_mime(&mime);
            if !is_image && !is_pdf && !is_audio && !is_video {
                return Err(LlmError::Media(format!("unsupported media mime type '{}'", att.mime_type)));
            }
            if is_audio && !self.supports_audio {
                return Err(LlmError::Media(format!("audio media '{}' is not supported by this wire protocol", att.mime_type)));
            }
            if is_video && !self.supports_video {
                return Err(LlmError::Media(format!("video media '{}' is not supported by this wire protocol", att.mime_type)));
            }
            if is_image && !caps.image_input {
                return Err(LlmError::Media("model route does not declare image_input capability".into()));
            }
            if is_pdf && !caps.native_pdf_input {
                return Err(LlmError::Media("model route does not declare native_pdf_input capability".into()));
            }
            if att.raw_bytes_len > self.max_bytes_per_item {
                return Err(LlmError::Media(format!("media '{}' ({} bytes) exceeds protocol limit ({} bytes)", att.filename, att.raw_bytes_len, self.max_bytes_per_item)));
            }
        }
        Ok(())
    }
}

/// Whether the model of a route can be given a file of this type as it is. A picture counts also for
/// a model that cannot see: that is answered with its own explanation.
pub fn takes_media(route: &ModelRouteConfig, mime: &str) -> bool {
    let (limits, mime) = (adapter_for(route.protocol).media_limits(), mime.trim().to_ascii_lowercase());
    matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp")
        || mime == "application/pdf" && route.capabilities.native_pdf_input
        || limits.supports_audio && is_supported_audio_mime(&mime)
        || limits.supports_video && is_supported_video_mime(&mime)
}

pub fn is_image_input_unsupported_error(err: &LlmError) -> bool {
    let body = match err {
        LlmError::Status { status: 400 | 415 | 422, body } => body.as_str(),
        LlmError::Wire(msg) => msg.as_str(),
        _ => return false,
    };
    let lower = body.to_ascii_lowercase();
    [
        "does not support image", "not support image", "image input is not supported",
        "image_url", "input_image", "vision is not supported", "not a multimodal",
        "does not support multimodal", "cannot read image", "unknown variant `image`",
    ].iter().any(|p| lower.contains(p))
        || (lower.contains("image") && (lower.contains("unsupported") || lower.contains("invalid content type")))
}

pub fn is_sampling_parameter_unsupported_error(err: &LlmError) -> bool {
    let body = match err {
        LlmError::Status { status: 400 | 422, body } => body.as_str(),
        LlmError::Wire(msg) => msg.as_str(),
        _ => return false,
    };
    let lower = body.to_ascii_lowercase();
    let mentions_param = ["temperature", "top_p", "topp", "top_k", "topk", "penalty", "seed"].iter().any(|p| lower.contains(p));
    mentions_param && [
        "unsupported", "not support", "does not support", "unknown parameter", "unrecognized",
        "not allowed", "not enabled", "only the default", "cannot be specified", "cannot both be specified",
        "must not be set", "invalid_request", "invalid value", "extra_forbidden",
    ].iter().any(|p| lower.contains(p))
}

pub trait ProviderWireAdapter: Send + Sync {
    fn protocol(&self) -> ModelProtocol;
    fn media_limits(&self) -> ProtocolMediaLimits;
    fn build_request(&self, route: &ModelRouteConfig, req: &StructuredModelRequest, stream: bool) -> Result<BuiltHttpRequest, LlmError> {
        self.build_request_with_params(route, req, &GenerationParams::default(), stream)
    }
    fn build_request_with_params(
        &self, route: &ModelRouteConfig, req: &StructuredModelRequest, _params: &GenerationParams, stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        self.build_request(route, req, stream)
    }
    fn decode_response(&self, route: &ModelRouteConfig, body: &Value) -> Result<NormalizedModelResponse, LlmError>;
    fn parse_sse_stream(
        &self, route: &ModelRouteConfig, reader: &mut dyn BufRead, on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.parse_sse_stream_cancellable(route, reader, None, on_delta)
    }
    fn parse_sse_stream_cancellable(
        &self, route: &ModelRouteConfig, reader: &mut dyn BufRead, _cancel: Option<Arc<AtomicBool>>, on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.parse_sse_stream(route, reader, on_delta)
    }
}

pub fn adapter_for(protocol: ModelProtocol) -> Box<dyn ProviderWireAdapter> {
    match protocol {
        ModelProtocol::OpenAiChat => Box::new(OpenAiChatAdapter),
        ModelProtocol::OpenAiResponses => Box::new(OpenAiResponsesAdapter),
        ModelProtocol::AnthropicMessages => Box::new(AnthropicMessagesAdapter),
        ModelProtocol::SiwcResponses => Box::new(SiwcResponsesAdapter),
        ModelProtocol::Gemini => Box::new(GeminiAdapter),
        ModelProtocol::AntigravityAcp => Box::new(AntigravityAcpAdapter),
    }
}

pub fn join_frozen_system_prefix(req: &StructuredModelRequest) -> String {
    req.frozen_system_prefix.iter().map(|b| b.text.trim()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n")
}

pub fn format_tail_reminders(reminders: &[RuntimeReminder]) -> Option<String> {
    (!reminders.is_empty()).then(|| {
        reminders.iter()
            .map(|r| format!("<runtime_reminder tag=\"{}\">\n{}\n</runtime_reminder>", r.tag, r.text.trim()))
            .collect::<Vec<_>>().join("\n\n")
    })
}

pub fn collect_request_media(req: &StructuredModelRequest) -> Vec<&MediaAttachment> {
    let mut out = Vec::new();
    for msg in &req.history {
        if let nola_types::HistoryMessage::User { media, .. } | nola_types::HistoryMessage::Tool { media, .. } = msg {
            out.extend(media.iter());
        }
    }
    out
}

/// Holds what the model sent when the arguments of a call are not valid JSON.
const UNREADABLE_ARGUMENTS: &str = "_unreadable_arguments";

/// Unreadable arguments stay with their call, so the turn goes on and the model
/// can send the call again.
pub fn parse_tool_arguments(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return Value::Object(serde_json::Map::new()); }
    match serde_json::from_str(trimmed) {
        Ok(val @ Value::Object(_)) => val,
        Ok(Value::Null) => Value::Object(serde_json::Map::new()),
        Ok(other) => json!({ "input": other }),
        Err(_) => json!({ UNREADABLE_ARGUMENTS: truncate_chars_with_ellipsis(trimmed, 2_000) }),
    }
}

/// Tells the model why a call was not run. `None` for readable arguments.
pub fn unreadable_arguments_error(arguments: &Value) -> Option<String> {
    let raw = arguments.get(UNREADABLE_ARGUMENTS)?.as_str()?;
    let reason = serde_json::from_str::<Value>(raw).err().map(|e| format!(" ({e})")).unwrap_or_default();
    Some(format!("The arguments were not valid JSON{reason}, so the tool did not run. Call it again with one complete JSON object. Escape quotes and line breaks inside strings."))
}

const TOOL_CALL_OPEN_TAG: &str = "<tool_call>";
const TOOL_CALL_CLOSE_TAG: &str = "</tool_call>";
const MINIMAX_TOOL_OPEN: &str = "<minimax:tool_call>";
const MINIMAX_TOOL_CLOSE: &str = "</minimax:tool_call>";
const FUNC_CALLS_OPEN: &str = "<function_calls>";
const FUNC_CALLS_CLOSE: &str = "</function_calls>";
const DS_CALLS_OPEN: &str = "<｜tool▁calls▁begin｜>";
const DS_CALLS_CLOSE: &str = "<｜tool▁calls▁end｜>";
const DS_CALL_OPEN: &str = "<｜tool▁call▁begin｜>";
const DS_CALL_CLOSE: &str = "<｜tool▁call▁end｜>";
const DS_SEP: &str = "<｜tool▁sep｜>";
const MISTRAL_TOOL_TAG: &str = "[TOOL_CALLS]";

fn strip_code_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest.find('\n').map_or(rest, |i| &rest[i + 1..]);
        if let Some(body) = after_lang.strip_suffix("```") { return body.trim(); }
    }
    trimmed
}

fn parse_xml_arg_value(raw: &str) -> Value {
    let trimmed = raw.trim();
    match trimmed {
        "" => Value::String(String::new()),
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        "null" => Value::Null,
        _ => {
            if let Ok(n) = trimmed.parse::<i64>() { return Value::Number(n.into()); }
            if (trimmed.starts_with('{') && trimmed.ends_with('}')) || (trimmed.starts_with('[') && trimmed.ends_with(']')) {
                if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) { return parsed; }
            }
            Value::String(trimmed.to_string())
        }
    }
}

fn parse_json_tool_call_value(v: &Value, call_idx: usize) -> Option<ModelToolCall> {
    let name = v.get("name").or_else(|| v.get("function").and_then(|f| f.get("name")))
        .and_then(Value::as_str).map(str::trim).unwrap_or("");
    if name.is_empty() { return None; }
    let call_id = v.get("id").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
        .map(ToString::to_string).unwrap_or_else(|| format!("inline_call_{call_idx}"));
    let raw_args = v.get("arguments").or_else(|| v.get("parameters")).or_else(|| v.get("input"))
        .or_else(|| v.get("function").and_then(|f| f.get("arguments")));
    let arguments = match raw_args {
        Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
        Some(other) => other.clone(),
        None => json!({}),
    };
    Some(ModelToolCall { call_id, name: name.to_string(), arguments })
}

fn extract_xml_attr(header: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let rest = header[header.find(&needle)? + needle.len()..].trim_start();
    if let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let inner = &rest[q.len_utf8()..];
        return Some(inner[..inner.find(q)?].trim().to_string());
    }
    let end = rest.find(|c: char| c.is_whitespace() || c == '>' || c == '/').unwrap_or(rest.len());
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

fn parse_invoke_blocks(block: &str, call_idx: &mut usize) -> Vec<ModelToolCall> {
    let (mut out, mut cursor) = (Vec::new(), block);
    while let Some(inv_start) = cursor.find("<invoke") {
        let after_inv = &cursor[inv_start + "<invoke".len()..];
        let Some(tag_end) = after_inv.find('>') else { break };
        let (header, body_start) = (&after_inv[..tag_end], &after_inv[tag_end + 1..]);
        let Some(inv_close) = body_start.find("</invoke>") else { break };
        let body = &body_start[..inv_close];
        cursor = &body_start[inv_close + "</invoke>".len()..];

        let name = extract_xml_attr(header, "name").unwrap_or_default();
        if name.is_empty() { continue; }
        let (mut args, mut pcur) = (serde_json::Map::new(), body);
        while let Some(p_start) = pcur.find("<parameter") {
            let after_p = &pcur[p_start + "<parameter".len()..];
            let Some(p_tag_end) = after_p.find('>') else { break };
            let (p_header, p_body_start) = (&after_p[..p_tag_end], &after_p[p_tag_end + 1..]);
            let Some(p_close) = p_body_start.find("</parameter>") else { break };
            let val_raw = &p_body_start[..p_close];
            pcur = &p_body_start[p_close + "</parameter>".len()..];
            let key = extract_xml_attr(p_header, "name").unwrap_or_else(|| {
                p_header.trim().strip_prefix('=').unwrap_or("").trim().trim_matches('"').trim_matches('\'').to_string()
            });
            if !key.is_empty() { args.insert(key, parse_xml_arg_value(val_raw)); }
        }
        *call_idx += 1;
        out.push(ModelToolCall { call_id: format!("inline_call_{}", *call_idx), name, arguments: Value::Object(args) });
    }
    out
}

fn parse_inline_tool_call_payload(payload: &str, call_idx: &mut usize) -> Vec<ModelToolCall> {
    let trimmed = strip_code_fences(payload);
    if trimmed.is_empty() { return Vec::new(); }

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let mut out = Vec::new();
            let items: Vec<&Value> = match &v { Value::Array(arr) => arr.iter().collect(), _ => vec![&v] };
            for item in items {
                *call_idx += 1;
                if let Some(tc) = parse_json_tool_call_value(item, *call_idx) { out.push(tc); }
            }
            if !out.is_empty() { return out; }
        }
    }

    if let Some(first_key) = trimmed.find("<arg_key>") {
        let name = trimmed[..first_key].trim();
        if !name.is_empty() {
            let (mut args, mut cursor) = (serde_json::Map::new(), &trimmed[first_key..]);
            while let Some(k_start) = cursor.find("<arg_key>") {
                let after_k = &cursor[k_start + "<arg_key>".len()..];
                let Some(k_end) = after_k.find("</arg_key>") else { break };
                let key = after_k[..k_end].trim();
                let after_k_close = &after_k[k_end + "</arg_key>".len()..];
                let Some(v_start) = after_k_close.find("<arg_value>") else { break };
                let after_v = &after_k_close[v_start + "<arg_value>".len()..];
                let Some(v_end) = after_v.find("</arg_value>") else { break };
                if !key.is_empty() { args.insert(key.to_string(), parse_xml_arg_value(&after_v[..v_end])); }
                cursor = &after_v[v_end + "</arg_value>".len()..];
            }
            *call_idx += 1;
            return vec![ModelToolCall { call_id: format!("inline_call_{}", *call_idx), name: name.to_string(), arguments: Value::Object(args) }];
        }
    }

    if let Some(fn_start) = trimmed.find("<function=") {
        let after_fn = &trimmed[fn_start + "<function=".len()..];
        if let Some(name_end) = after_fn.find('>') {
            let name = after_fn[..name_end].trim().trim_matches('"').trim_matches('\'');
            if !name.is_empty() {
                let (mut args, mut cursor) = (serde_json::Map::new(), &after_fn[name_end + 1..]);
                while let Some(p_start) = cursor.find("<parameter=") {
                    let after_p = &cursor[p_start + "<parameter=".len()..];
                    let Some(p_name_end) = after_p.find('>') else { break };
                    let key = after_p[..p_name_end].trim().trim_matches('"').trim_matches('\'');
                    let after_p_open = &after_p[p_name_end + 1..];
                    let Some(p_val_end) = after_p_open.find("</parameter>") else { break };
                    if !key.is_empty() { args.insert(key.to_string(), parse_xml_arg_value(&after_p_open[..p_val_end])); }
                    cursor = &after_p_open[p_val_end + "</parameter>".len()..];
                }
                *call_idx += 1;
                return vec![ModelToolCall { call_id: format!("inline_call_{}", *call_idx), name: name.to_string(), arguments: Value::Object(args) }];
            }
        }
    }

    if trimmed.contains("<invoke") {
        let parsed = parse_invoke_blocks(trimmed, call_idx);
        if !parsed.is_empty() { return parsed; }
    }

    if trimmed.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':' | '.')) {
        *call_idx += 1;
        return vec![ModelToolCall { call_id: format!("inline_call_{}", *call_idx), name: trimmed.to_string(), arguments: json!({}) }];
    }
    Vec::new()
}

pub fn extract_inline_thinking(content: &str) -> (String, Option<String>) {
    const TAG_PAIRS: &[(&str, &str)] = &[("<think>", "</think>"), ("<thought>", "</thought>"), ("<reasoning>", "</reasoning>")];
    if !TAG_PAIRS.iter().any(|(open, _)| content.contains(open)) { return (content.to_string(), None); }
    let (mut cleaned, mut thought, mut cursor) = (String::with_capacity(content.len()), String::new(), content);
    while !cursor.is_empty() {
        let Some((pos, open, close)) = TAG_PAIRS.iter()
            .filter_map(|(o, c)| cursor.find(o).map(|p| (p, *o, *c))).min_by_key(|(p, _, _)| *p) else {
            cleaned.push_str(cursor);
            break;
        };
        cleaned.push_str(&cursor[..pos]);
        let after_open = &cursor[pos + open.len()..];
        let (block, next_cursor) = match after_open.find(close) {
            Some(end) => (after_open[..end].trim(), &after_open[end + close.len()..]),
            None => (after_open.trim(), ""),
        };
        if !block.is_empty() {
            if !thought.is_empty() { thought.push('\n'); }
            thought.push_str(block);
        }
        cursor = next_cursor;
    }
    (cleaned.trim_start().to_string(), (!thought.is_empty()).then_some(thought))
}

fn extract_tagged_blocks(
    working: &str, open: &str, close: &str, keep_unparsed: bool,
    calls: &mut Vec<ModelToolCall>, mut parse: impl FnMut(&str) -> Vec<ModelToolCall>,
) -> String {
    if !working.contains(open) { return working.to_string(); }
    let (mut next, mut cursor) = (String::with_capacity(working.len()), working);
    while let Some(start) = cursor.find(open) {
        next.push_str(&cursor[..start]);
        let after_open = &cursor[start + open.len()..];
        let Some(end) = after_open.find(close) else {
            next.push_str(&cursor[start..]);
            return next;
        };
        let parsed = parse(&after_open[..end]);
        if !parsed.is_empty() {
            calls.extend(parsed);
        } else if keep_unparsed {
            next.push_str(&cursor[start..start + open.len() + end + close.len()]);
        }
        cursor = &after_open[end + close.len()..];
    }
    next.push_str(cursor);
    next
}

pub fn extract_inline_tool_calls(content: &str) -> (String, Vec<ModelToolCall>) {
    if ![TOOL_CALL_OPEN_TAG, MINIMAX_TOOL_OPEN, FUNC_CALLS_OPEN, DS_CALL_OPEN, MISTRAL_TOOL_TAG].iter().any(|t| content.contains(t)) {
        return (content.to_string(), Vec::new());
    }
    let (mut working, mut calls, mut call_idx) = (content.to_string(), Vec::new(), 0usize);

    working = extract_tagged_blocks(&working, TOOL_CALL_OPEN_TAG, TOOL_CALL_CLOSE_TAG, true, &mut calls, |inner| {
        parse_inline_tool_call_payload(inner, &mut call_idx)
    });
    for (open, close) in [(MINIMAX_TOOL_OPEN, MINIMAX_TOOL_CLOSE), (FUNC_CALLS_OPEN, FUNC_CALLS_CLOSE)] {
        working = extract_tagged_blocks(&working, open, close, true, &mut calls, |inner| {
            parse_invoke_blocks(inner, &mut call_idx)
        });
    }
    if working.contains(DS_CALL_OPEN) {
        working = extract_tagged_blocks(&working, DS_CALL_OPEN, DS_CALL_CLOSE, false, &mut calls, |inner| {
            let Some(sep_idx) = inner.find(DS_SEP) else { return Vec::new() };
            let after_sep = inner[sep_idx + DS_SEP.len()..].trim();
            let (name, rest) = after_sep.find('\n').map_or((after_sep, ""), |nl| (after_sep[..nl].trim(), after_sep[nl + 1..].trim()));
            if name.is_empty() { return Vec::new(); }
            let args_str = strip_code_fences(rest);
            let arguments = if args_str.is_empty() { json!({}) } else { serde_json::from_str(args_str).unwrap_or_else(|_| json!({})) };
            call_idx += 1;
            vec![ModelToolCall { call_id: format!("inline_call_{call_idx}"), name: name.to_string(), arguments }]
        }).replace(DS_CALLS_OPEN, "").replace(DS_CALLS_CLOSE, "");
    }
    if let Some(pos) = working.find(MISTRAL_TOOL_TAG) {
        let (before, after) = (&working[..pos], working[pos + MISTRAL_TOOL_TAG.len()..].trim());
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(after) {
            let parsed: Vec<_> = arr.iter().filter_map(|item| { call_idx += 1; parse_json_tool_call_value(item, call_idx) }).collect();
            if !parsed.is_empty() {
                calls.extend(parsed);
                working = before.to_string();
            }
        }
    }
    if !calls.is_empty() { (working.trim_end().to_string(), calls) } else { (content.to_string(), calls) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineStreamSegment {
    Text(String),
    Reasoning(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StreamFilterMode {
    Normal,
    InThinking(&'static str),
    InHiddenTool(&'static str),
    InMistralTail,
}

const STREAM_OPEN_RULES: &[(&str, StreamFilterMode)] = &[
    ("<think>", StreamFilterMode::InThinking("</think>")),
    ("<thought>", StreamFilterMode::InThinking("</thought>")),
    ("<reasoning>", StreamFilterMode::InThinking("</reasoning>")),
    (TOOL_CALL_OPEN_TAG, StreamFilterMode::InHiddenTool(TOOL_CALL_CLOSE_TAG)),
    (MINIMAX_TOOL_OPEN, StreamFilterMode::InHiddenTool(MINIMAX_TOOL_CLOSE)),
    (FUNC_CALLS_OPEN, StreamFilterMode::InHiddenTool(FUNC_CALLS_CLOSE)),
    (DS_CALLS_OPEN, StreamFilterMode::InHiddenTool(DS_CALLS_CLOSE)),
    (DS_CALL_OPEN, StreamFilterMode::InHiddenTool(DS_CALL_CLOSE)),
    (MISTRAL_TOOL_TAG, StreamFilterMode::InMistralTail),
];

pub struct InlineToolCallStreamFilter {
    pending: String,
    mode: StreamFilterMode,
}

impl Default for InlineToolCallStreamFilter {
    fn default() -> Self { Self::new() }
}

impl InlineToolCallStreamFilter {
    pub fn new() -> Self { Self { pending: String::new(), mode: StreamFilterMode::Normal } }

    fn push_segment(out: &mut Vec<InlineStreamSegment>, is_reasoning: bool, slice: &str) {
        if slice.is_empty() { return; }
        match (is_reasoning, out.last_mut()) {
            (true, Some(InlineStreamSegment::Reasoning(prev))) | (false, Some(InlineStreamSegment::Text(prev))) => prev.push_str(slice),
            (true, _) => out.push(InlineStreamSegment::Reasoning(slice.to_string())),
            (false, _) => out.push(InlineStreamSegment::Text(slice.to_string())),
        }
    }

    fn collect_text(segs: Vec<InlineStreamSegment>) -> String {
        segs.into_iter().filter_map(|s| match s { InlineStreamSegment::Text(t) => Some(t), _ => None }).collect()
    }

    pub fn push_segments(&mut self, delta: &str) -> Vec<InlineStreamSegment> {
        let mut out = Vec::new();
        if delta.is_empty() { return out; }
        self.pending.push_str(delta);
        loop {
            match self.mode {
                StreamFilterMode::InMistralTail => { self.pending.clear(); break; }
                StreamFilterMode::InHiddenTool(close_tag) => {
                    if let Some(close_idx) = self.pending.find(close_tag) {
                        self.pending.drain(..close_idx + close_tag.len());
                        self.mode = StreamFilterMode::Normal;
                    } else {
                        let keep = close_tag.len().saturating_sub(1);
                        if self.pending.len() > keep {
                            let mut cut = self.pending.len() - keep;
                            while !self.pending.is_char_boundary(cut) { cut += 1; }
                            self.pending.drain(..cut);
                        }
                        break;
                    }
                }
                StreamFilterMode::InThinking(close_tag) => {
                    if let Some(close_idx) = self.pending.find(close_tag) {
                        Self::push_segment(&mut out, true, &self.pending[..close_idx]);
                        self.pending.drain(..close_idx + close_tag.len());
                        self.mode = StreamFilterMode::Normal;
                    } else {
                        if let Some(lt_idx) = self.pending.rfind('<').filter(|&i| close_tag.starts_with(&self.pending[i..])) {
                            Self::push_segment(&mut out, true, &self.pending[..lt_idx]);
                            self.pending.drain(..lt_idx);
                        } else {
                            Self::push_segment(&mut out, true, &self.pending);
                            self.pending.clear();
                        }
                        break;
                    }
                }
                StreamFilterMode::Normal => {
                    let earliest = STREAM_OPEN_RULES.iter()
                        .filter_map(|(tag, next_mode)| self.pending.find(tag).map(|idx| (idx, *tag, *next_mode)))
                        .min_by_key(|(idx, _, _)| *idx);
                    if let Some((idx, tag, next_mode)) = earliest {
                        Self::push_segment(&mut out, false, &self.pending[..idx]);
                        self.pending.drain(..idx + tag.len());
                        self.mode = next_mode;
                        continue;
                    }
                    let hold_from = ['<', '['].into_iter()
                        .filter_map(|t| self.pending.rfind(t))
                        .filter(|&pos| STREAM_OPEN_RULES.iter().any(|(tag, _)| tag.starts_with(&self.pending[pos..])))
                        .min();
                    if let Some(pos) = hold_from {
                        Self::push_segment(&mut out, false, &self.pending[..pos]);
                        self.pending.drain(..pos);
                    } else {
                        Self::push_segment(&mut out, false, &self.pending);
                        self.pending.clear();
                    }
                    break;
                }
            }
        }
        out
    }

    pub fn push(&mut self, delta: &str) -> String { Self::collect_text(self.push_segments(delta)) }

    pub fn finish_segments(&mut self) -> Vec<InlineStreamSegment> {
        let rem = std::mem::take(&mut self.pending);
        let mode = std::mem::replace(&mut self.mode, StreamFilterMode::Normal);
        if rem.is_empty() { return Vec::new(); }
        match mode {
            StreamFilterMode::Normal => vec![InlineStreamSegment::Text(rem)],
            StreamFilterMode::InThinking(_) => vec![InlineStreamSegment::Reasoning(rem)],
            StreamFilterMode::InHiddenTool(_) | StreamFilterMode::InMistralTail => Vec::new(),
        }
    }

    pub fn finish(&mut self) -> String { Self::collect_text(self.finish_segments()) }
}

#[allow(clippy::too_many_arguments)]
pub fn finalize_response(
    response_id: Option<String>, response_model: Option<String>, content: String,
    reasoning: Option<String>, tool_calls: Vec<ModelToolCall>,
    stop_reason: ModelStopReason, usage: TokenUsage, continuation: Option<ProviderContinuation>,
) -> NormalizedModelResponse {
    ResponseTextMode::Inline.finalize(NormalizedModelResponse {
        response_id, response_model, content, reasoning, tool_calls, stop_reason, usage, continuation,
    })
}

pub(crate) fn is_gpt6(model: &str) -> bool {
    model == "gpt-6" || model.starts_with("gpt-6-") || model.starts_with("gpt-6.")
}

pub(crate) fn is_openai_api(endpoint: &url::Url) -> bool {
    endpoint.host_str().is_some_and(|host| host.trim_end_matches('.') == "api.openai.com")
}

/// OpenAI sends calls and reasoning separately. Treating examples in its text
/// as inline control tags can execute a tool the provider never requested.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResponseTextMode {
    Inline,
    Structured,
}

impl ResponseTextMode {
    pub(crate) fn for_openai(route: &ModelRouteConfig) -> Self {
        // A relay can carry the same structured GPT-6 stream on another host.
        if route.protocol == ModelProtocol::SiwcResponses
            || is_gpt6(&route.model)
            || url::Url::parse(&route.endpoint).as_ref().is_ok_and(is_openai_api)
        {
            Self::Structured
        } else {
            // Compatible servers can still use inline thinking and tool formats.
            Self::Inline
        }
    }

    pub(crate) fn finalize(self, mut response: NormalizedModelResponse) -> NormalizedModelResponse {
        let allow_calls = allows_tool_calls(response.stop_reason);
        if self == Self::Inline {
            let (text, thought) = extract_inline_thinking(&response.content);
            if let Some(thought) = thought {
                response.content = text;
                let reasoning = response.reasoning.get_or_insert_with(String::new);
                if !reasoning.is_empty() {
                    reasoning.push('\n');
                }
                reasoning.push_str(&thought);
            }
            if allow_calls && response.tool_calls.is_empty() {
                let (text, calls) = extract_inline_tool_calls(&response.content);
                if !calls.is_empty() {
                    response.content = text;
                    response.tool_calls = calls;
                }
            }
        }
        if !allow_calls {
            response.tool_calls.clear();
        } else if !response.tool_calls.is_empty() {
            response.stop_reason = ModelStopReason::ToolCalls;
        }
        response.reasoning = response.reasoning.filter(|r| !r.is_empty());
        response
    }
}

pub(crate) fn apply_tool_choice(body: &mut serde_json::Map<String, Value>, params: &GenerationParams, protocol: ModelProtocol) {
    use nola_types::ToolChoice::*;
    if protocol == ModelProtocol::AnthropicMessages {
        let mut choice = match &params.tool_choice {
            Some(Disabled) => json!({"type": "none"}),
            Some(Required) => json!({"type": "any"}),
            Some(Named(name)) => json!({"type": "tool", "name": name}),
            Some(Auto) => json!({"type": "auto"}),
            None if params.parallel_tool_calls == Some(false) => json!({"type": "auto"}),
            None => return,
        };
        if params.parallel_tool_calls == Some(false) && choice["type"] != "none" {
            choice["disable_parallel_tool_use"] = json!(true);
        }
        body.insert("tool_choice".into(), choice);
        return;
    }
    if let Some(parallel) = params.parallel_tool_calls { body.insert("parallel_tool_calls".into(), json!(parallel)); }
    if let Some(mode) = &params.tool_choice {
        let choice = match mode {
            Disabled => json!("none"),
            Auto => json!("auto"),
            Required => json!("required"),
            Named(name) if protocol == ModelProtocol::OpenAiChat => json!({"type":"function","function":{"name":name}}),
            Named(name) => json!({"type":"function","name":name}),
        };
        body.insert("tool_choice".into(), choice);
    }
}
