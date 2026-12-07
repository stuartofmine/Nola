// SPDX-License-Identifier: Apache-2.0
//! Shared `ProviderWireAdapter` trait, per-protocol media validation,
//! tail-reminder formatting, and atomic `OutputLimit` response finalization.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_types::{
    GenerationParams, MediaAttachment, ModelCapabilities, ModelProtocol, ModelRouteConfig,
    ModelStopReason, ModelStreamDelta, ModelToolCall, NormalizedModelResponse,
    ProviderContinuation, RuntimeReminder, StructuredModelRequest, TokenUsage,
};
use serde_json::Value;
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
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn extract_html_title(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start_tag = lower.find("<title")?;
    let after_open = lower[start_tag..].find('>')? + start_tag + 1;
    let end_tag = lower[after_open..].find("</title>")? + after_open;
    let title = collapse_whitespace(&html[after_open..end_tag]);
    if title.is_empty() {
        None
    } else {
        Some(title)
    }
}

fn strip_html_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len().min(512));
    let mut in_tag = false;
    let mut in_script_or_style = false;
    let lower = html.to_ascii_lowercase();
    let bytes = html.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() && out.len() < 1024 {
        if !in_tag && bytes[i] == b'<' {
            if lower[i..].starts_with("<script") || lower[i..].starts_with("<style") {
                in_script_or_style = true;
            } else if lower[i..].starts_with("</script") || lower[i..].starts_with("</style") {
                in_script_or_style = false;
            }
            in_tag = true;
            out.push(' ');
            i += 1;
            continue;
        }
        if in_tag {
            if bytes[i] == b'>' {
                in_tag = false;
            }
            i += 1;
            continue;
        }
        if !in_script_or_style {
            if let Some(ch) = html[i..].chars().next() {
                out.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        } else {
            i += 1;
        }
    }
    collapse_whitespace(&out)
}

/// Extract a concise, human-readable provider error message from raw JSON, HTML, or plain-text bodies.
pub fn extract_provider_error_message(body: &str) -> String {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
        let root = if let Some(first) = val.as_array().and_then(|arr| arr.first()) {
            first
        } else {
            &val
        };
        let msg = root
            .pointer("/error/message")
            .and_then(|v| v.as_str())
            .or_else(|| root.pointer("/error/error/message").and_then(|v| v.as_str()))
            .or_else(|| root.get("message").and_then(|v| v.as_str()))
            .or_else(|| root.get("detail").and_then(|v| v.as_str()))
            .or_else(|| root.get("error").and_then(|v| v.as_str()))
            .or_else(|| root.pointer("/error/details/0/message").and_then(|v| v.as_str()))
            .map(collapse_whitespace)
            .filter(|s| !s.is_empty());

        let code = root
            .pointer("/error/code")
            .or_else(|| root.pointer("/error/type"))
            .or_else(|| root.pointer("/error/status"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if let Some(m) = msg {
            let formatted = match code {
                Some(c) if !m.to_ascii_lowercase().contains(&c.to_ascii_lowercase()) => {
                    format!("{m} [{c}]")
                }
                _ => m,
            };
            return truncate_chars_with_ellipsis(&formatted, 240);
        }
    }

    let head_lower: String = trimmed.chars().take(256).collect::<String>().to_ascii_lowercase();
    if head_lower.contains("<!doctype html")
        || head_lower.contains("<html")
        || head_lower.contains("<head")
        || head_lower.contains("<body")
        || head_lower.contains("<title>")
    {
        if let Some(title) = extract_html_title(trimmed) {
            return truncate_chars_with_ellipsis(&title, 180);
        }
        let stripped = strip_html_tags(trimmed);
        if !stripped.is_empty() {
            return truncate_chars_with_ellipsis(&stripped, 180);
        }
        return "gateway returned an HTML error page".to_string();
    }

    truncate_chars_with_ellipsis(&collapse_whitespace(trimmed), 240)
}

/// Format an `LlmError` into a clean, actionable user-facing message (no raw JSON/HTML dumps).
pub fn format_user_friendly_llm_error(err: &LlmError) -> String {
    match err {
        LlmError::Status { status, body } => {
            let detail = extract_provider_error_message(body);
            let with_detail = |prefix: &str, hint: &str| {
                if detail.is_empty() {
                    format!("{prefix} (HTTP {status}). {hint}")
                } else {
                    format!("{prefix} (HTTP {status}): {detail}. {hint}")
                }
            };
            match *status {
                401 => with_detail(
                    "Authentication failed",
                    "Check your API key or sign-in credentials (/model or Settings).",
                ),
                403 => with_detail(
                    "Access denied",
                    "Verify API key permissions, billing, or account/region access.",
                ),
                404 => with_detail(
                    "Model or endpoint not found",
                    "Check the configured model ID and provider base URL.",
                ),
                408 => with_detail(
                    "Provider request timed out",
                    "Please retry or check network connectivity.",
                ),
                429 => with_detail(
                    "Rate limit or quota exceeded",
                    "Wait a moment before retrying, or check your provider quota/plan.",
                ),
                500 | 502 | 503 | 504 | 529 => with_detail(
                    "Provider service temporarily unavailable",
                    "This is an upstream outage or overload — please retry shortly.",
                ),
                _ => {
                    if detail.is_empty() {
                        format!("Provider returned HTTP {status}.")
                    } else {
                        format!("Provider returned HTTP {status}: {detail}")
                    }
                }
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
        LlmError::Cancelled => "Request cancelled.".to_string(),
        LlmError::RepetitiveReasoning => {
            "Model entered a repetitive reasoning loop and was stopped.".to_string()
        }
        LlmError::Wire(m) => {
            format!("Provider stream error: {}", truncate_chars_with_ellipsis(&collapse_whitespace(m), 240))
        }
        LlmError::Media(m) => format!("Media attachment error: {m}"),
        LlmError::Io(e) => format!("Stream I/O error: {e}"),
        LlmError::Json(e) => format!("Invalid JSON response from provider: {e}"),
    }
}

impl LlmError {
    pub fn user_friendly_message(&self) -> String {
        format_user_friendly_llm_error(self)
    }
}

fn is_context_overflow_body(body: &str) -> bool {
    let lower = body.to_ascii_lowercase();
    lower.contains("context_length_exceeded")
        || lower.contains("context length")
        || lower.contains("maximum context")
        || lower.contains("too many tokens")
        || lower.contains("token limit")
        || lower.contains("prompt is too long")
        || lower.contains("input is too long")
        || lower.contains("payload too large")
}

impl From<&LlmError> for nola_types::CanonicalError {
    fn from(err: &LlmError) -> Self {
        use nola_types::{CanonicalError, ErrorCategory, RecoveryAction};

        let user_message = err.user_friendly_message();
        let debug_detail = err.to_string();
        let build = |code: &str,
                     category: ErrorCategory,
                     http_status: Option<u16>,
                     retryable: bool,
                     action: RecoveryAction,
                     with_debug: bool| {
            let mut e = CanonicalError::new(code, category, user_message)
                .with_retryable(retryable)
                .with_recovery_action(action);
            if let Some(status) = http_status {
                e = e.with_http_status(status);
            }
            if with_debug {
                e = e.with_debug_detail(debug_detail);
            }
            e
        };

        let (code, category, http_status, retryable, action, with_debug) = match err {
            LlmError::Status { status, body }
                if matches!(*status, 400 | 413 | 422) && is_context_overflow_body(body) =>
            {
                (
                    "context_overflow",
                    ErrorCategory::Validation,
                    Some(*status),
                    false,
                    RecoveryAction::SwitchModel,
                    true,
                )
            }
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
                let (code, status) = if lower.contains("timed out") || lower.contains("timeout") {
                    ("network_timeout", 504)
                } else {
                    ("network_error", 503)
                };
                (code, ErrorCategory::Network, Some(status), true, RecoveryAction::CheckNetwork, true)
            }
            LlmError::Cancelled => ("cancelled", ErrorCategory::Cancelled, None, false, RecoveryAction::None, false),
            LlmError::RepetitiveReasoning => ("repetitive_reasoning", ErrorCategory::Upstream, None, false, RecoveryAction::EditAndRetry, true),
            LlmError::Wire(_) => ("upstream_wire_error", ErrorCategory::Upstream, None, true, RecoveryAction::Retry, true),
            LlmError::Media(_) => ("invalid_media", ErrorCategory::Validation, None, false, RecoveryAction::EditAndRetry, true),
            LlmError::Io(_) => ("network_io_error", ErrorCategory::Network, None, true, RecoveryAction::CheckNetwork, true),
            LlmError::Json(_) => ("upstream_invalid_json", ErrorCategory::Upstream, None, true, RecoveryAction::Retry, true),
        };
        build(code, category, http_status, retryable, action, with_debug)
    }
}

impl From<LlmError> for nola_types::CanonicalError {
    fn from(err: LlmError) -> Self {
        Self::from(&err)
    }
}

/// Normalize a route's `reasoning_effort` for wire transmission.
///
/// Returns `None` for `None`, blank strings, `"auto"`, `"automatic"`, and `"default"`
/// (case-insensitive) so provider-default selections NEVER leak onto the wire.
pub fn normalized_wire_reasoning_effort(raw: Option<&str>) -> Option<&str> {
    let trimmed = raw?.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("automatic")
        || trimmed.eq_ignore_ascii_case("default")
    {
        return None;
    }
    Some(trimmed)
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

/// Returns true when `mime` is a supported inline audio MIME type.
pub fn is_supported_audio_mime(mime: &str) -> bool {
    audio_format_for_mime(mime).is_some()
}

/// Wire HTTP request built by a `ProviderWireAdapter`.
#[derive(Debug, Clone)]
pub struct BuiltHttpRequest {
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: Value,
}

/// Per-protocol media guardrails enforced uniformly across ALL 5 wire adapters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtocolMediaLimits {
    pub max_bytes_per_item: usize,
    pub max_items_per_request: usize,
    pub supports_audio: bool,
}

impl ProtocolMediaLimits {
    pub const ANTHROPIC: Self = Self {
        max_bytes_per_item: 5 * 1024 * 1024,
        max_items_per_request: 80,
        supports_audio: false,
    };

    pub const OPENAI: Self = Self {
        max_bytes_per_item: 20 * 1024 * 1024,
        max_items_per_request: 80,
        supports_audio: false,
    };

    pub const OPENAI_CHAT: Self = Self {
        max_bytes_per_item: 20 * 1024 * 1024,
        max_items_per_request: 80,
        supports_audio: true,
    };

    pub const GEMINI: Self = Self {
        max_bytes_per_item: 20 * 1024 * 1024,
        max_items_per_request: 80,
        supports_audio: true,
    };

    pub fn validate_all(
        &self,
        attachments: &[&MediaAttachment],
        caps: &ModelCapabilities,
    ) -> Result<(), LlmError> {
        if attachments.len() > self.max_items_per_request {
            return Err(LlmError::Media(format!(
                "media attachment count {} exceeds protocol cap {}",
                attachments.len(),
                self.max_items_per_request
            )));
        }
        for att in attachments {
            let mime = att.mime_type.trim().to_ascii_lowercase();
            let is_image = matches!(
                mime.as_str(),
                "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
            );
            let is_pdf = mime == "application/pdf";
            let is_audio = is_supported_audio_mime(&mime);
            if !is_image && !is_pdf && !is_audio {
                return Err(LlmError::Media(format!(
                    "unsupported media mime type '{}'",
                    att.mime_type
                )));
            }
            if is_audio && !self.supports_audio {
                return Err(LlmError::Media(format!(
                    "audio media '{}' is not supported by this wire protocol",
                    att.mime_type
                )));
            }
            if is_image && !caps.image_input {
                return Err(LlmError::Media(
                    "model route does not declare image_input capability".into(),
                ));
            }
            if is_pdf && !caps.native_pdf_input {
                return Err(LlmError::Media(
                    "model route does not declare native_pdf_input capability".into(),
                ));
            }
            if att.raw_bytes_len > self.max_bytes_per_item {
                return Err(LlmError::Media(format!(
                    "media '{}' ({} bytes) exceeds protocol limit ({} bytes)",
                    att.filename, att.raw_bytes_len, self.max_bytes_per_item
                )));
            }
        }
        Ok(())
    }
}

/// Detect provider HTTP/wire rejections indicating that the target model or endpoint
/// does not accept multimodal image inputs, enabling seamless single-source reactive
/// downgrade across CLI, TUI, Web, Windows, macOS, iOS, and Android.
pub fn is_image_input_unsupported_error(err: &LlmError) -> bool {
    let body = match err {
        LlmError::Status {
            status: 400 | 415 | 422,
            body,
        } => body.as_str(),
        LlmError::Wire(msg) => msg.as_str(),
        _ => return false,
    };
    let lower = body.to_ascii_lowercase();
    lower.contains("does not support image")
        || lower.contains("not support image")
        || lower.contains("image input is not supported")
        || lower.contains("image_url")
        || lower.contains("input_image")
        || lower.contains("vision is not supported")
        || lower.contains("not a multimodal")
        || lower.contains("does not support multimodal")
        || lower.contains("cannot read image")
        || lower.contains("unknown variant `image`")
        || (lower.contains("unsupported") && lower.contains("image"))
        || (lower.contains("invalid content type") && lower.contains("image"))
}

/// Detect provider HTTP/wire rejections indicating that the target model or endpoint
/// does not accept explicit sampling parameters (`temperature`, `top_p`, `top_k`),
/// allowing the engine to strip them and retry automatically without failing the turn.
pub fn is_sampling_parameter_unsupported_error(err: &LlmError) -> bool {
    let body = match err {
        LlmError::Status {
            status: 400 | 422,
            body,
        } => body.as_str(),
        LlmError::Wire(msg) => msg.as_str(),
        _ => return false,
    };
    let lower = body.to_ascii_lowercase();
    let mentions_param = lower.contains("temperature")
        || lower.contains("top_p")
        || lower.contains("topp")
        || lower.contains("top_k")
        || lower.contains("topk");
    if !mentions_param {
        return false;
    }
    lower.contains("unsupported")
        || lower.contains("not support")
        || lower.contains("does not support")
        || lower.contains("unknown parameter")
        || lower.contains("unrecognized")
        || lower.contains("not allowed")
        || lower.contains("only the default")
        || lower.contains("cannot be specified")
        || lower.contains("cannot both be specified")
        || lower.contains("must not be set")
        || lower.contains("invalid_request")
        || lower.contains("invalid value")
        || lower.contains("extra_forbidden")
}

/// Uniform wire adapter implemented by all supported LLM protocols.
pub trait ProviderWireAdapter: Send + Sync {
    fn protocol(&self) -> ModelProtocol;
    fn media_limits(&self) -> ProtocolMediaLimits;
    fn build_request(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        self.build_request_with_params(route, req, &GenerationParams::default(), stream)
    }
    fn build_request_with_params(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        _params: &GenerationParams,
        stream: bool,
    ) -> Result<BuiltHttpRequest, LlmError> {
        self.build_request(route, req, stream)
    }
    fn decode_response(
        &self,
        route: &ModelRouteConfig,
        body: &Value,
    ) -> Result<NormalizedModelResponse, LlmError>;
    fn parse_sse_stream(
        &self,
        route: &ModelRouteConfig,
        reader: &mut dyn BufRead,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.parse_sse_stream_cancellable(route, reader, None, on_delta)
    }
    fn parse_sse_stream_cancellable(
        &self,
        route: &ModelRouteConfig,
        reader: &mut dyn BufRead,
        cancel: Option<Arc<AtomicBool>>,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let _ = cancel;
        self.parse_sse_stream(route, reader, on_delta)
    }
}

/// Resolve the canonical wire adapter for a `ModelProtocol`.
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

/// Join frozen leading system blocks deterministically.
pub fn join_frozen_system_prefix(req: &StructuredModelRequest) -> String {
    req.frozen_system_prefix
        .iter()
        .map(|b| b.text.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Format ephemeral tail reminders as a single trailing `user` message block.
/// NEVER emitted as `system` or `developer`, preserving leading KV cache!
pub fn format_tail_reminders(reminders: &[RuntimeReminder]) -> Option<String> {
    if reminders.is_empty() {
        return None;
    }
    let body = reminders
        .iter()
        .map(|r| format!("<runtime_reminder tag=\"{}\">\n{}\n</runtime_reminder>", r.tag, r.text.trim()))
        .collect::<Vec<_>>()
        .join("\n\n");
    Some(body)
}

/// Collect all inline media attachments across `req.history` for upfront validation.
pub fn collect_request_media(req: &StructuredModelRequest) -> Vec<&MediaAttachment> {
    let mut out = Vec::new();
    for msg in &req.history {
        match msg {
            nola_types::HistoryMessage::User { media, .. }
            | nola_types::HistoryMessage::Tool { media, .. } => {
                out.extend(media.iter());
            }
            nola_types::HistoryMessage::Assistant { .. } => {}
        }
    }
    out
}

/// Parse tool-call JSON arguments safely without crashing on empty strings,
/// always normalizing to a JSON object so Anthropic/OpenAI tool schemas stay valid.
pub fn parse_tool_arguments(raw: &str) -> Result<Value, LlmError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Value::Object(serde_json::Map::new()));
    }
    let val: Value = serde_json::from_str(trimmed)
        .map_err(|e| LlmError::Wire(format!("malformed tool call JSON arguments: {e}")))?;
    match val {
        Value::Object(_) => Ok(val),
        Value::Null => Ok(Value::Object(serde_json::Map::new())),
        other => Ok(serde_json::json!({ "input": other })),
    }
}

/// Canonical response finalizer shared across ALL 4 wire protocols!
///
/// Architectural invariant:
/// Whenever `stop_reason == OutputLimit` or `ContentFilter`, any partially generated
/// `tool_calls` are ATOMICALLY DISCARDED so truncated JSON arguments can never
/// corrupt files or clobber a safety refusal.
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

/// Strip optional markdown code fences (````json ... ``` ````) around an inline payload.
fn strip_code_fences(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .find('\n')
            .map(|i| &rest[i + 1..])
            .unwrap_or(rest);
        if let Some(body) = after_lang.strip_suffix("```") {
            return body.trim();
        }
    }
    trimmed
}

/// Coerce an XML tool argument value into a JSON scalar/collection when unambiguous,
/// otherwise keep it as a plain trimmed string.
fn parse_xml_arg_value(raw: &str) -> Value {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Value::String(String::new());
    }
    if trimmed == "true" {
        return Value::Bool(true);
    }
    if trimmed == "false" {
        return Value::Bool(false);
    }
    if trimmed == "null" {
        return Value::Null;
    }
    if let Ok(n) = trimmed.parse::<i64>() {
        return Value::Number(n.into());
    }
    if (trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
    {
        if let Ok(parsed) = serde_json::from_str::<Value>(trimmed) {
            return parsed;
        }
    }
    Value::String(trimmed.to_string())
}

fn parse_json_tool_call_value(v: &Value, call_idx: usize) -> Option<ModelToolCall> {
    let name = v
        .get("name")
        .or_else(|| v.get("function").and_then(|f| f.get("name")))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if name.is_empty() {
        return None;
    }
    let id = v
        .get("id")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("inline_call_{call_idx}"));
    let raw_args = v
        .get("arguments")
        .or_else(|| v.get("parameters"))
        .or_else(|| v.get("input"))
        .or_else(|| v.get("function").and_then(|f| f.get("arguments")));
    let arguments = match raw_args {
        Some(Value::String(s)) => {
            serde_json::from_str::<Value>(s).unwrap_or_else(|_| serde_json::json!({}))
        }
        Some(other) => other.clone(),
        None => serde_json::json!({}),
    };
    Some(ModelToolCall {
        call_id: id,
        name: name.to_string(),
        arguments,
    })
}

/// Parse `<invoke name="NAME"><parameter name="K">V</parameter>...</invoke>` blocks
/// used by MiniMax (`<minimax:tool_call>`) and Anthropic-style `<function_calls>` XML.
fn parse_invoke_blocks(block: &str, call_idx: &mut usize) -> Vec<ModelToolCall> {
    let mut out = Vec::new();
    let mut cursor = block;
    while let Some(inv_start) = cursor.find("<invoke") {
        let after_inv = &cursor[inv_start + "<invoke".len()..];
        let Some(tag_end) = after_inv.find('>') else {
            break;
        };
        let header = &after_inv[..tag_end];
        let body_start = &after_inv[tag_end + 1..];
        let Some(inv_close) = body_start.find("</invoke>") else {
            break;
        };
        let body = &body_start[..inv_close];
        cursor = &body_start[inv_close + "</invoke>".len()..];

        let name = extract_xml_attr(header, "name").unwrap_or_default();
        if name.is_empty() {
            continue;
        }
        let mut args = serde_json::Map::new();
        let mut pcur = body;
        while let Some(p_start) = pcur.find("<parameter") {
            let after_p = &pcur[p_start + "<parameter".len()..];
            let Some(p_tag_end) = after_p.find('>') else {
                break;
            };
            let p_header = &after_p[..p_tag_end];
            let p_body_start = &after_p[p_tag_end + 1..];
            let Some(p_close) = p_body_start.find("</parameter>") else {
                break;
            };
            let val_raw = &p_body_start[..p_close];
            pcur = &p_body_start[p_close + "</parameter>".len()..];

            let key = extract_xml_attr(p_header, "name").unwrap_or_else(|| {
                p_header
                    .trim()
                    .strip_prefix('=')
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string()
            });
            if !key.is_empty() {
                args.insert(key, parse_xml_arg_value(val_raw));
            }
        }
        *call_idx += 1;
        out.push(ModelToolCall {
            call_id: format!("inline_call_{}", *call_idx),
            name,
            arguments: Value::Object(args),
        });
    }
    out
}

fn extract_xml_attr(header: &str, attr: &str) -> Option<String> {
    let needle = format!("{attr}=");
    let idx = header.find(&needle)?;
    let rest = header[idx + needle.len()..].trim_start();
    if let Some(q) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let inner = &rest[q.len_utf8()..];
        let end = inner.find(q)?;
        return Some(inner[..end].trim().to_string());
    }
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
        .unwrap_or(rest.len());
    let val = rest[..end].trim();
    (!val.is_empty()).then(|| val.to_string())
}

/// Parse a single `<tool_call>...</tool_call>` inner payload in JSON (raw or fenced),
/// `<arg_key>/<arg_value>`, `<function=name><parameter=k>v</parameter></function>`,
/// `<invoke name="...">`, or zero-arg bare tool name format.
fn parse_inline_tool_call_payload(payload: &str, call_idx: &mut usize) -> Vec<ModelToolCall> {
    let trimmed = strip_code_fences(payload);
    if trimmed.is_empty() {
        return Vec::new();
    }

    // 1. Standard JSON payload: {"name": "...", "arguments": {...}} or [{...}, ...]
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
            let mut out = Vec::new();
            match &v {
                Value::Array(arr) => {
                    for item in arr {
                        *call_idx += 1;
                        if let Some(tc) = parse_json_tool_call_value(item, *call_idx) {
                            out.push(tc);
                        }
                    }
                }
                _ => {
                    *call_idx += 1;
                    if let Some(tc) = parse_json_tool_call_value(&v, *call_idx) {
                        out.push(tc);
                    }
                }
            }
            if !out.is_empty() {
                return out;
            }
        }
    }

    // 2. GLM / Qwen / MiniMax XML format:
    //    web_search<arg_key>max_results</arg_key><arg_value>8</arg_value>...
    if let Some(first_key) = trimmed.find("<arg_key>") {
        let name = trimmed[..first_key].trim();
        if !name.is_empty() {
            let mut args = serde_json::Map::new();
            let mut cursor = &trimmed[first_key..];
            while let Some(k_start) = cursor.find("<arg_key>") {
                let after_k = &cursor[k_start + "<arg_key>".len()..];
                let Some(k_end) = after_k.find("</arg_key>") else {
                    break;
                };
                let key = after_k[..k_end].trim();
                let after_k_close = &after_k[k_end + "</arg_key>".len()..];
                let Some(v_start) = after_k_close.find("<arg_value>") else {
                    break;
                };
                let after_v = &after_k_close[v_start + "<arg_value>".len()..];
                let Some(v_end) = after_v.find("</arg_value>") else {
                    break;
                };
                let val_raw = &after_v[..v_end];
                if !key.is_empty() {
                    args.insert(key.to_string(), parse_xml_arg_value(val_raw));
                }
                cursor = &after_v[v_end + "</arg_value>".len()..];
            }
            *call_idx += 1;
            return vec![ModelToolCall {
                call_id: format!("inline_call_{}", *call_idx),
                name: name.to_string(),
                arguments: Value::Object(args),
            }];
        }
    }

    // 3. Qwen3 XML format:
    //    <function=web_search><parameter=query>...</parameter></function>
    if let Some(fn_start) = trimmed.find("<function=") {
        let after_fn = &trimmed[fn_start + "<function=".len()..];
        if let Some(name_end) = after_fn.find('>') {
            let name = after_fn[..name_end]
                .trim()
                .trim_matches('"')
                .trim_matches('\'');
            if !name.is_empty() {
                let mut args = serde_json::Map::new();
                let mut cursor = &after_fn[name_end + 1..];
                while let Some(p_start) = cursor.find("<parameter=") {
                    let after_p = &cursor[p_start + "<parameter=".len()..];
                    let Some(p_name_end) = after_p.find('>') else {
                        break;
                    };
                    let key = after_p[..p_name_end]
                        .trim()
                        .trim_matches('"')
                        .trim_matches('\'');
                    let after_p_open = &after_p[p_name_end + 1..];
                    let Some(p_val_end) = after_p_open.find("</parameter>") else {
                        break;
                    };
                    let val_raw = &after_p_open[..p_val_end];
                    if !key.is_empty() {
                        args.insert(key.to_string(), parse_xml_arg_value(val_raw));
                    }
                    cursor = &after_p_open[p_val_end + "</parameter>".len()..];
                }
                *call_idx += 1;
                return vec![ModelToolCall {
                    call_id: format!("inline_call_{}", *call_idx),
                    name: name.to_string(),
                    arguments: Value::Object(args),
                }];
            }
        }
    }

    // 4. <invoke name="...">...</invoke> inside <tool_call>
    if trimmed.contains("<invoke") {
        let parsed = parse_invoke_blocks(trimmed, call_idx);
        if !parsed.is_empty() {
            return parsed;
        }
    }

    // 5. Bare zero-argument tool name: <tool_call>get_current_time</tool_call>
    if trimmed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == ':' || c == '.')
    {
        *call_idx += 1;
        return vec![ModelToolCall {
            call_id: format!("inline_call_{}", *call_idx),
            name: trimmed.to_string(),
            arguments: serde_json::json!({}),
        }];
    }

    Vec::new()
}

/// Extract inline `<think>...</think>`, `<thought>...</thought>`, and
/// `<reasoning>...</reasoning>` blocks from model text content.
pub fn extract_inline_thinking(content: &str) -> (String, Option<String>) {
    const TAG_PAIRS: &[(&str, &str)] = &[
        ("<think>", "</think>"),
        ("<thought>", "</thought>"),
        ("<reasoning>", "</reasoning>"),
    ];
    if !TAG_PAIRS.iter().any(|(open, _)| content.contains(open)) {
        return (content.to_string(), None);
    }
    let mut cleaned = String::with_capacity(content.len());
    let mut thought = String::new();
    let mut cursor = content;

    while !cursor.is_empty() {
        let next = TAG_PAIRS
            .iter()
            .filter_map(|(open, close)| cursor.find(open).map(|pos| (pos, *open, *close)))
            .min_by_key(|(pos, _, _)| *pos);
        let Some((pos, open, close)) = next else {
            cleaned.push_str(cursor);
            break;
        };
        cleaned.push_str(&cursor[..pos]);
        let after_open = &cursor[pos + open.len()..];
        if let Some(end) = after_open.find(close) {
            let block = after_open[..end].trim();
            if !block.is_empty() {
                if !thought.is_empty() {
                    thought.push('\n');
                }
                thought.push_str(block);
            }
            cursor = &after_open[end + close.len()..];
        } else {
            let block = after_open.trim();
            if !block.is_empty() {
                if !thought.is_empty() {
                    thought.push('\n');
                }
                thought.push_str(block);
            }
            break;
        }
    }
    let reasoning = (!thought.is_empty()).then_some(thought);
    (cleaned.trim_start().to_string(), reasoning)
}

/// Extract inline tool calls across all major non-OpenAI / open-weight formats:
/// - `<tool_call>...</tool_call>` (JSON, `<arg_key>/<arg_value>`, Qwen3 `<function=...>`, `<invoke>`, bare name)
/// - `<minimax:tool_call>...</minimax:tool_call>` and `<function_calls>...</function_calls>`
/// - DeepSeek `<｜tool▁call▁begin｜>...<｜tool▁call▁end｜>`
/// - Mistral `[TOOL_CALLS][...]`
pub fn extract_inline_tool_calls(content: &str) -> (String, Vec<ModelToolCall>) {
    let has_any = content.contains(TOOL_CALL_OPEN_TAG)
        || content.contains(MINIMAX_TOOL_OPEN)
        || content.contains(FUNC_CALLS_OPEN)
        || content.contains(DS_CALL_OPEN)
        || content.contains(MISTRAL_TOOL_TAG);
    if !has_any {
        return (content.to_string(), Vec::new());
    }

    let mut working = content.to_string();
    let mut calls = Vec::new();
    let mut call_idx = 0usize;

    // A. <tool_call>...</tool_call>
    if working.contains(TOOL_CALL_OPEN_TAG) {
        let mut next = String::with_capacity(working.len());
        let mut cursor = working.as_str();
        while let Some(start) = cursor.find(TOOL_CALL_OPEN_TAG) {
            next.push_str(&cursor[..start]);
            let after_open = &cursor[start + TOOL_CALL_OPEN_TAG.len()..];
            if let Some(end) = after_open.find(TOOL_CALL_CLOSE_TAG) {
                let parsed = parse_inline_tool_call_payload(&after_open[..end], &mut call_idx);
                if !parsed.is_empty() {
                    calls.extend(parsed);
                } else {
                    next.push_str(
                        &cursor[start..start + TOOL_CALL_OPEN_TAG.len() + end + TOOL_CALL_CLOSE_TAG.len()],
                    );
                }
                cursor = &after_open[end + TOOL_CALL_CLOSE_TAG.len()..];
            } else {
                next.push_str(&cursor[start..]);
                cursor = "";
                break;
            }
        }
        next.push_str(cursor);
        working = next;
    }

    // B. <minimax:tool_call>...</minimax:tool_call> and <function_calls>...</function_calls>
    for (open, close) in [
        (MINIMAX_TOOL_OPEN, MINIMAX_TOOL_CLOSE),
        (FUNC_CALLS_OPEN, FUNC_CALLS_CLOSE),
    ] {
        if !working.contains(open) {
            continue;
        }
        let mut next = String::with_capacity(working.len());
        let mut cursor = working.as_str();
        while let Some(start) = cursor.find(open) {
            next.push_str(&cursor[..start]);
            let after_open = &cursor[start + open.len()..];
            if let Some(end) = after_open.find(close) {
                let parsed = parse_invoke_blocks(&after_open[..end], &mut call_idx);
                if !parsed.is_empty() {
                    calls.extend(parsed);
                } else {
                    next.push_str(&cursor[start..start + open.len() + end + close.len()]);
                }
                cursor = &after_open[end + close.len()..];
            } else {
                next.push_str(&cursor[start..]);
                cursor = "";
                break;
            }
        }
        next.push_str(cursor);
        working = next;
    }

    // C. DeepSeek <｜tool▁call▁begin｜>function<｜tool▁sep｜>NAME\n```json\n{...}\n```<｜tool▁call▁end｜>
    if working.contains(DS_CALL_OPEN) {
        let mut next = String::with_capacity(working.len());
        let mut cursor = working.as_str();
        while let Some(start) = cursor.find(DS_CALL_OPEN) {
            next.push_str(&cursor[..start]);
            let after_open = &cursor[start + DS_CALL_OPEN.len()..];
            if let Some(end) = after_open.find(DS_CALL_CLOSE) {
                let inner = &after_open[..end];
                if let Some(sep_idx) = inner.find(DS_SEP) {
                    let after_sep = inner[sep_idx + DS_SEP.len()..].trim();
                    let (name, rest) = match after_sep.find('\n') {
                        Some(nl) => (after_sep[..nl].trim(), after_sep[nl + 1..].trim()),
                        None => (after_sep.trim(), ""),
                    };
                    if !name.is_empty() {
                        let args_str = strip_code_fences(rest);
                        let arguments = if args_str.is_empty() {
                            serde_json::json!({})
                        } else {
                            serde_json::from_str::<Value>(args_str)
                                .unwrap_or_else(|_| serde_json::json!({}))
                        };
                        call_idx += 1;
                        calls.push(ModelToolCall {
                            call_id: format!("inline_call_{call_idx}"),
                            name: name.to_string(),
                            arguments,
                        });
                    }
                }
                cursor = &after_open[end + DS_CALL_CLOSE.len()..];
            } else {
                next.push_str(&cursor[start..]);
                cursor = "";
                break;
            }
        }
        next.push_str(cursor);
        working = next.replace(DS_CALLS_OPEN, "").replace(DS_CALLS_CLOSE, "");
    }

    // D. Mistral [TOOL_CALLS][{"name":...,"arguments":...}]
    if let Some(pos) = working.find(MISTRAL_TOOL_TAG) {
        let before = &working[..pos];
        let after = working[pos + MISTRAL_TOOL_TAG.len()..].trim();
        if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(after) {
            let mut parsed = Vec::new();
            for item in &arr {
                call_idx += 1;
                if let Some(tc) = parse_json_tool_call_value(item, call_idx) {
                    parsed.push(tc);
                }
            }
            if !parsed.is_empty() {
                calls.extend(parsed);
                working = before.to_string();
            }
        }
    }

    if !calls.is_empty() {
        (working.trim_end().to_string(), calls)
    } else {
        (content.to_string(), calls)
    }
}

/// Output segment produced by `InlineToolCallStreamFilter`.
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

/// Incremental streaming filter that:
/// 1. Routes `<think>...</think>`, `<thought>...</thought>`, `<reasoning>...</reasoning>`
///    live into `InlineStreamSegment::Reasoning`
/// 2. Suppresses raw inline tool-call XML/control tags across all model families so
///    markup never leaks into the chat bubble
/// 3. Emits ordinary text with zero latency.
pub struct InlineToolCallStreamFilter {
    pending: String,
    mode: StreamFilterMode,
}

impl Default for InlineToolCallStreamFilter {
    fn default() -> Self {
        Self::new()
    }
}

impl InlineToolCallStreamFilter {
    pub fn new() -> Self {
        Self {
            pending: String::new(),
            mode: StreamFilterMode::Normal,
        }
    }

    fn push_segment(out: &mut Vec<InlineStreamSegment>, is_reasoning: bool, slice: &str) {
        if slice.is_empty() {
            return;
        }
        if is_reasoning {
            if let Some(InlineStreamSegment::Reasoning(prev)) = out.last_mut() {
                prev.push_str(slice);
                return;
            }
            out.push(InlineStreamSegment::Reasoning(slice.to_string()));
        } else {
            if let Some(InlineStreamSegment::Text(prev)) = out.last_mut() {
                prev.push_str(slice);
                return;
            }
            out.push(InlineStreamSegment::Text(slice.to_string()));
        }
    }

    /// Feed a streamed text delta and return ordered `Text` / `Reasoning` segments.
    pub fn push_segments(&mut self, delta: &str) -> Vec<InlineStreamSegment> {
        let mut out = Vec::new();
        if delta.is_empty() {
            return out;
        }
        self.pending.push_str(delta);

        loop {
            match self.mode {
                StreamFilterMode::InMistralTail => {
                    self.pending.clear();
                    break;
                }
                StreamFilterMode::InHiddenTool(close_tag) => {
                    if let Some(close_idx) = self.pending.find(close_tag) {
                        self.pending.drain(..close_idx + close_tag.len());
                        self.mode = StreamFilterMode::Normal;
                    } else {
                        let keep = close_tag.len().saturating_sub(1);
                        if self.pending.len() > keep {
                            let mut cut = self.pending.len() - keep;
                            while !self.pending.is_char_boundary(cut) {
                                cut += 1;
                            }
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
                    } else if let Some(lt_idx) = self.pending.rfind('<') {
                        let tail = &self.pending[lt_idx..];
                        if close_tag.starts_with(tail) {
                            Self::push_segment(&mut out, true, &self.pending[..lt_idx]);
                            self.pending.drain(..lt_idx);
                        } else {
                            Self::push_segment(&mut out, true, &self.pending);
                            self.pending.clear();
                        }
                        break;
                    } else {
                        Self::push_segment(&mut out, true, &self.pending);
                        self.pending.clear();
                        break;
                    }
                }
                StreamFilterMode::Normal => {
                    let earliest = STREAM_OPEN_RULES
                        .iter()
                        .filter_map(|(tag, next_mode)| {
                            self.pending.find(tag).map(|idx| (idx, *tag, *next_mode))
                        })
                        .min_by_key(|(idx, _, _)| *idx);
                    if let Some((idx, tag, next_mode)) = earliest {
                        Self::push_segment(&mut out, false, &self.pending[..idx]);
                        self.pending.drain(..idx + tag.len());
                        self.mode = next_mode;
                        continue;
                    }
                    // Check if the trailing slice could be a partial prefix of any open tag.
                    let mut hold_from: Option<usize> = None;
                    for trigger in ['<', '['] {
                        if let Some(pos) = self.pending.rfind(trigger) {
                            let tail = &self.pending[pos..];
                            if STREAM_OPEN_RULES.iter().any(|(tag, _)| tag.starts_with(tail)) {
                                hold_from = Some(match hold_from {
                                    Some(prev) => prev.min(pos),
                                    None => pos,
                                });
                            }
                        }
                    }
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

    /// Convenience helper returning only visible text (for callers that don't split reasoning).
    pub fn push(&mut self, delta: &str) -> String {
        self.push_segments(delta)
            .into_iter()
            .filter_map(|seg| match seg {
                InlineStreamSegment::Text(t) => Some(t),
                InlineStreamSegment::Reasoning(_) => None,
            })
            .collect()
    }

    /// Flush any buffered fragment at end-of-stream.
    pub fn finish_segments(&mut self) -> Vec<InlineStreamSegment> {
        let mut out = Vec::new();
        let rem = std::mem::take(&mut self.pending);
        if rem.is_empty() {
            return out;
        }
        match self.mode {
            StreamFilterMode::Normal => out.push(InlineStreamSegment::Text(rem)),
            StreamFilterMode::InThinking(_) => out.push(InlineStreamSegment::Reasoning(rem)),
            StreamFilterMode::InHiddenTool(_) | StreamFilterMode::InMistralTail => {}
        }
        self.mode = StreamFilterMode::Normal;
        out
    }

    /// Flush any non-tool-call buffered text fragment at end-of-stream.
    pub fn finish(&mut self) -> String {
        self.finish_segments()
            .into_iter()
            .filter_map(|seg| match seg {
                InlineStreamSegment::Text(t) => Some(t),
                InlineStreamSegment::Reasoning(_) => None,
            })
            .collect()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn finalize_response(
    response_id: Option<String>,
    response_model: Option<String>,
    mut content: String,
    mut reasoning: Option<String>,
    mut tool_calls: Vec<ModelToolCall>,
    mut stop_reason: ModelStopReason,
    usage: TokenUsage,
    continuation: Option<ProviderContinuation>,
) -> NormalizedModelResponse {
    // 1. Extract inline <think>/<thought>/<reasoning> tags if present in content.
    let (without_think, inline_reasoning) = extract_inline_thinking(&content);
    if let Some(ir) = inline_reasoning {
        content = without_think;
        match reasoning.as_mut() {
            Some(existing) if !existing.is_empty() => {
                existing.push('\n');
                existing.push_str(&ir);
            }
            _ => reasoning = Some(ir),
        }
    }

    // 2. Extract inline tool calls if native tool_calls is empty and stop_reason permits.
    if !allows_tool_calls(stop_reason) {
        tool_calls.clear();
    } else {
        if tool_calls.is_empty() {
            let (cleaned, extracted) = extract_inline_tool_calls(&content);
            if !extracted.is_empty() {
                content = cleaned;
                tool_calls = extracted;
            }
        }
        if !tool_calls.is_empty() {
            stop_reason = ModelStopReason::ToolCalls;
        }
    }
    let reasoning = reasoning.filter(|r| !r.is_empty());
    NormalizedModelResponse {
        response_id,
        response_model,
        content,
        reasoning,
        tool_calls,
        stop_reason,
        usage,
        continuation,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nola_types::{CanonicalError, ErrorCategory, RecoveryAction};

    #[test]
    fn llm_error_conversions_preserve_friendly_message_and_classify_accurately() {
        let e401 = LlmError::Status {
            status: 401,
            body: r#"{"error":{"message":"Invalid API key","type":"invalid_request_error","stack":"secret_trace"}}"#.into(),
        };
        let c401 = CanonicalError::from(&e401);
        assert_eq!(c401.category, ErrorCategory::Auth);
        assert_eq!(c401.recovery_action, RecoveryAction::Reauthenticate);
        assert!(!c401.retryable);
        assert_eq!(c401.default_http_status(), 401);
        assert!(c401.user_message.contains("Invalid API key"));
        assert!(!c401.user_message.contains("secret_trace"));
        assert!(c401.debug_detail.as_deref().unwrap().contains("secret_trace"));

        let e429 = LlmError::Status {
            status: 429,
            body: r#"{"error":{"message":"Too many requests"}}"#.into(),
        };
        let c429 = CanonicalError::from(&e429);
        assert_eq!(c429.category, ErrorCategory::RateLimit);
        assert_eq!(c429.recovery_action, RecoveryAction::WaitAndRetry);
        assert!(c429.retryable);
        assert_eq!(c429.default_http_status(), 429);

        let e500 = LlmError::Status {
            status: 500,
            body: "<html><head><title>500 Internal Server Error</title></head><body>raw trace</body></html>".into(),
        };
        let c500 = CanonicalError::from(&e500);
        assert_eq!(c500.category, ErrorCategory::Upstream);
        assert_eq!(c500.recovery_action, RecoveryAction::Retry);
        assert!(c500.retryable);
        assert_eq!(c500.default_http_status(), 500);
        assert!(!c500.user_message.contains("<html>"));
        assert!(c500.debug_detail.as_deref().unwrap().contains("raw trace"));

        let e_ctx = LlmError::Status {
            status: 400,
            body: r#"{"error":{"code":"context_length_exceeded","message":"Maximum context length exceeded"}}"#.into(),
        };
        let c_ctx = CanonicalError::from(&e_ctx);
        assert_eq!(c_ctx.code, "context_overflow");
        assert_eq!(c_ctx.category, ErrorCategory::Validation);
        assert_eq!(c_ctx.recovery_action, RecoveryAction::SwitchModel);
        assert!(!c_ctx.retryable);

        let c_cancel = CanonicalError::from(&LlmError::Cancelled);
        assert_eq!(c_cancel.category, ErrorCategory::Cancelled);
        assert_eq!(c_cancel.recovery_action, RecoveryAction::None);
        assert!(!c_cancel.retryable);
        assert_eq!(c_cancel.default_http_status(), 499);
    }

    #[test]
    fn extract_inline_tool_calls_parses_xml_arg_key_value_qwen_function_and_json() {
        let raw = "我来帮你搜一下最新的新闻。先查一下。<tool_call>web_search<arg_key>max_results</arg_key><arg_value>8</arg_value><arg_key>query</arg_key><arg_value>最新新闻 汇总</arg_value></tool_call>";
        let resp = finalize_response(
            Some("r1".into()),
            Some("glm".into()),
            raw.into(),
            None,
            Vec::new(),
            ModelStopReason::Stop,
            TokenUsage::default(),
            None,
        );
        assert_eq!(resp.content, "我来帮你搜一下最新的新闻。先查一下。");
        assert_eq!(resp.stop_reason, ModelStopReason::ToolCalls);
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].name, "web_search");
        assert_eq!(resp.tool_calls[0].arguments["max_results"], serde_json::json!(8));
        assert_eq!(resp.tool_calls[0].arguments["query"], serde_json::json!("最新新闻 汇总"));

        let qwen_raw = "Checking now.<tool_call><function=read_file><parameter=path>README.md</parameter></function></tool_call>";
        let (cleaned_q, q_calls) = extract_inline_tool_calls(qwen_raw);
        assert_eq!(cleaned_q, "Checking now.");
        assert_eq!(q_calls.len(), 1);
        assert_eq!(q_calls[0].name, "read_file");
        assert_eq!(q_calls[0].arguments["path"], serde_json::json!("README.md"));

        let json_raw = "Running.<tool_call>{\"name\":\"web_search\",\"arguments\":{\"query\":\"rust\"}}</tool_call>";
        let (cleaned_j, j_calls) = extract_inline_tool_calls(json_raw);
        assert_eq!(cleaned_j, "Running.");
        assert_eq!(j_calls.len(), 1);
        assert_eq!(j_calls[0].name, "web_search");
        assert_eq!(j_calls[0].arguments["query"], serde_json::json!("rust"));
    }

    #[test]
    fn inline_tool_call_stream_filter_suppresses_split_xml_tags_and_preserves_normal_lt() {
        let mut filter = InlineToolCallStreamFilter::new();
        let chunks = [
            "我来帮你搜一下。",
            "a < b 且 ",
            "<tool",
            "_call>web_search<arg_key>query</arg_key>",
            "<arg_value>新闻</arg_value></tool_",
            "call>完成",
        ];
        let mut emitted = String::new();
        for c in chunks {
            emitted.push_str(&filter.push(c));
        }
        emitted.push_str(&filter.finish());
        assert_eq!(emitted, "我来帮你搜一下。a < b 且 完成");
    }

    #[test]
    fn extract_inline_tool_calls_supports_minimax_anthropic_deepseek_mistral_and_zero_arg() {
        // 1. MiniMax <minimax:tool_call><invoke name="...">
        let minimax = "先查一下。<minimax:tool_call><invoke name=\"web_search\"><parameter name=\"query\">Rust 2026</parameter><parameter name=\"max_results\">5</parameter></invoke></minimax:tool_call>";
        let (clean_m, calls_m) = extract_inline_tool_calls(minimax);
        assert_eq!(clean_m, "先查一下。");
        assert_eq!(calls_m.len(), 1);
        assert_eq!(calls_m[0].name, "web_search");
        assert_eq!(calls_m[0].arguments["query"], serde_json::json!("Rust 2026"));
        assert_eq!(calls_m[0].arguments["max_results"], serde_json::json!(5));

        // 2. Anthropic-style <function_calls><invoke name="...">
        let ant = "<function_calls><invoke name=\"read_file\"><parameter name=\"path\">Cargo.toml</parameter></invoke></function_calls>";
        let (clean_a, calls_a) = extract_inline_tool_calls(ant);
        assert_eq!(clean_a, "");
        assert_eq!(calls_a.len(), 1);
        assert_eq!(calls_a[0].name, "read_file");
        assert_eq!(calls_a[0].arguments["path"], serde_json::json!("Cargo.toml"));

        // 3. DeepSeek V3/R1 full-width delimiter format
        let ds = "好的。<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>web_search\n```json\n{\"query\":\"DeepSeek\"}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>";
        let (clean_d, calls_d) = extract_inline_tool_calls(ds);
        assert_eq!(clean_d, "好的。");
        assert_eq!(calls_d.len(), 1);
        assert_eq!(calls_d[0].name, "web_search");
        assert_eq!(calls_d[0].arguments["query"], serde_json::json!("DeepSeek"));

        // 4. Mistral [TOOL_CALLS][...]
        let mistral = "Searching.[TOOL_CALLS][{\"name\":\"web_search\",\"arguments\":{\"query\":\"Mistral\"}}]";
        let (clean_mi, calls_mi) = extract_inline_tool_calls(mistral);
        assert_eq!(clean_mi, "Searching.");
        assert_eq!(calls_mi.len(), 1);
        assert_eq!(calls_mi[0].name, "web_search");
        assert_eq!(calls_mi[0].arguments["query"], serde_json::json!("Mistral"));

        // 5. Bare zero-arg <tool_call>get_current_time</tool_call>
        let bare = "查下时间。<tool_call>get_current_time</tool_call>";
        let (clean_b, calls_b) = extract_inline_tool_calls(bare);
        assert_eq!(clean_b, "查下时间。");
        assert_eq!(calls_b.len(), 1);
        assert_eq!(calls_b[0].name, "get_current_time");
        assert_eq!(calls_b[0].arguments, serde_json::json!({}));

        // 6. Markdown-fenced JSON inside <tool_call>
        let fenced = "<tool_call>\n```json\n{\"name\":\"list_files\",\"arguments\":{\"path\":\".\"}}\n```\n</tool_call>";
        let (clean_f, calls_f) = extract_inline_tool_calls(fenced);
        assert_eq!(clean_f, "");
        assert_eq!(calls_f.len(), 1);
        assert_eq!(calls_f[0].name, "list_files");
        assert_eq!(calls_f[0].arguments["path"], serde_json::json!("."));
    }

    #[test]
    fn inline_thinking_and_streaming_filter_route_think_and_thought_live() {
        let raw = "<think>先分析问题</think>好的。<thought>需要搜索</thought><minimax:tool_call><invoke name=\"web_search\"><parameter name=\"query\">news</parameter></invoke></minimax:tool_call>";
        let resp = finalize_response(
            Some("r2".into()),
            Some("minimax".into()),
            raw.into(),
            None,
            Vec::new(),
            ModelStopReason::Stop,
            TokenUsage::default(),
            None,
        );
        assert_eq!(resp.content, "好的。");
        assert_eq!(resp.reasoning.as_deref(), Some("先分析问题\n需要搜索"));
        assert_eq!(resp.stop_reason, ModelStopReason::ToolCalls);
        assert_eq!(resp.tool_calls.len(), 1);
        assert_eq!(resp.tool_calls[0].name, "web_search");

        // Verify live chunk-by-chunk streaming splits Reasoning and suppresses MiniMax/Mistral tool tags.
        let mut filter = InlineToolCallStreamFilter::new();
        let chunks = [
            "<thi",
            "nk>一步步",
            "思考</thi",
            "nk>结论是：",
            "x < 10 ",
            "[TOOL_",
            "CALLS][{\"name\":\"web_search\",\"arguments\":{}}]",
        ];
        let mut visible = String::new();
        let mut reasoning = String::new();
        for c in chunks {
            for seg in filter.push_segments(c) {
                match seg {
                    InlineStreamSegment::Text(t) => visible.push_str(&t),
                    InlineStreamSegment::Reasoning(r) => reasoning.push_str(&r),
                }
            }
        }
        for seg in filter.finish_segments() {
            match seg {
                InlineStreamSegment::Text(t) => visible.push_str(&t),
                InlineStreamSegment::Reasoning(r) => reasoning.push_str(&r),
            }
        }
        assert_eq!(reasoning, "一步步思考");
        assert_eq!(visible, "结论是：x < 10 ");
    }
}
