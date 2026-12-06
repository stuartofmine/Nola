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
use crate::gemini::GeminiAdapter;
use crate::openai_chat::OpenAiChatAdapter;
use crate::openai_responses::OpenAiResponsesAdapter;
use crate::siwc::SiwcResponsesAdapter;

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

        match err {
            LlmError::Status { status, body } => {
                if matches!(*status, 400 | 413 | 422) && is_context_overflow_body(body) {
                    return CanonicalError::new(
                        "context_overflow",
                        ErrorCategory::Validation,
                        user_message,
                    )
                    .with_http_status(*status)
                    .with_retryable(false)
                    .with_recovery_action(RecoveryAction::SwitchModel)
                    .with_debug_detail(debug_detail);
                }
                match *status {
                    401 => CanonicalError::new("unauthorized", ErrorCategory::Auth, user_message)
                        .with_http_status(401)
                        .with_retryable(false)
                        .with_recovery_action(RecoveryAction::Reauthenticate)
                        .with_debug_detail(debug_detail),
                    403 => CanonicalError::new("forbidden", ErrorCategory::Auth, user_message)
                        .with_http_status(403)
                        .with_retryable(false)
                        .with_recovery_action(RecoveryAction::Reauthenticate)
                        .with_debug_detail(debug_detail),
                    404 => CanonicalError::new(
                        "model_not_found",
                        ErrorCategory::NotFound,
                        user_message,
                    )
                    .with_http_status(404)
                    .with_retryable(false)
                    .with_recovery_action(RecoveryAction::ConfigureModel)
                    .with_debug_detail(debug_detail),
                    408 => CanonicalError::new(
                        "network_timeout",
                        ErrorCategory::Network,
                        user_message,
                    )
                    .with_http_status(408)
                    .with_retryable(true)
                    .with_recovery_action(RecoveryAction::Retry)
                    .with_debug_detail(debug_detail),
                    429 => CanonicalError::new(
                        "rate_limited",
                        ErrorCategory::RateLimit,
                        user_message,
                    )
                    .with_http_status(429)
                    .with_retryable(true)
                    .with_recovery_action(RecoveryAction::WaitAndRetry)
                    .with_debug_detail(debug_detail),
                    500..=599 => CanonicalError::new(
                        "upstream_error",
                        ErrorCategory::Upstream,
                        user_message,
                    )
                    .with_http_status(*status)
                    .with_retryable(true)
                    .with_recovery_action(RecoveryAction::Retry)
                    .with_debug_detail(debug_detail),
                    400..=499 => CanonicalError::new(
                        "invalid_request",
                        ErrorCategory::Validation,
                        user_message,
                    )
                    .with_http_status(*status)
                    .with_retryable(false)
                    .with_recovery_action(RecoveryAction::EditAndRetry)
                    .with_debug_detail(debug_detail),
                    _ => CanonicalError::new(
                        "upstream_error",
                        ErrorCategory::Upstream,
                        user_message,
                    )
                    .with_http_status(*status)
                    .with_retryable(false)
                    .with_recovery_action(RecoveryAction::Retry)
                    .with_debug_detail(debug_detail),
                }
            }
            LlmError::Http(msg) => {
                let lower = msg.to_ascii_lowercase();
                let is_timeout = lower.contains("timed out") || lower.contains("timeout");
                let (code, status) = if is_timeout {
                    ("network_timeout", 504)
                } else {
                    ("network_error", 503)
                };
                CanonicalError::new(code, ErrorCategory::Network, user_message)
                    .with_http_status(status)
                    .with_retryable(true)
                    .with_recovery_action(RecoveryAction::CheckNetwork)
                    .with_debug_detail(debug_detail)
            }
            LlmError::Cancelled => {
                CanonicalError::new("cancelled", ErrorCategory::Cancelled, user_message)
                    .with_retryable(false)
                    .with_recovery_action(RecoveryAction::None)
            }
            LlmError::RepetitiveReasoning => CanonicalError::new(
                "repetitive_reasoning",
                ErrorCategory::Upstream,
                user_message,
            )
            .with_retryable(false)
            .with_recovery_action(RecoveryAction::EditAndRetry)
            .with_debug_detail(debug_detail),
            LlmError::Wire(_) => CanonicalError::new(
                "upstream_wire_error",
                ErrorCategory::Upstream,
                user_message,
            )
            .with_retryable(true)
            .with_recovery_action(RecoveryAction::Retry)
            .with_debug_detail(debug_detail),
            LlmError::Media(_) => CanonicalError::new(
                "invalid_media",
                ErrorCategory::Validation,
                user_message,
            )
            .with_retryable(false)
            .with_recovery_action(RecoveryAction::EditAndRetry)
            .with_debug_detail(debug_detail),
            LlmError::Io(_) => CanonicalError::new(
                "network_io_error",
                ErrorCategory::Network,
                user_message,
            )
            .with_retryable(true)
            .with_recovery_action(RecoveryAction::CheckNetwork)
            .with_debug_detail(debug_detail),
            LlmError::Json(_) => CanonicalError::new(
                "upstream_invalid_json",
                ErrorCategory::Upstream,
                user_message,
            )
            .with_retryable(true)
            .with_recovery_action(RecoveryAction::Retry)
            .with_debug_detail(debug_detail),
        }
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
    ) -> Result<BuiltHttpRequest, LlmError>;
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
    ) -> Result<NormalizedModelResponse, LlmError>;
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
#[allow(clippy::too_many_arguments)]
pub fn finalize_response(
    response_id: Option<String>,
    response_model: Option<String>,
    content: String,
    reasoning: Option<String>,
    mut tool_calls: Vec<ModelToolCall>,
    mut stop_reason: ModelStopReason,
    usage: TokenUsage,
    continuation: Option<ProviderContinuation>,
) -> NormalizedModelResponse {
    if matches!(
        stop_reason,
        ModelStopReason::OutputLimit | ModelStopReason::ContentFilter
    ) {
        tool_calls.clear();
    } else if !tool_calls.is_empty() {
        stop_reason = ModelStopReason::ToolCalls;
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
}
