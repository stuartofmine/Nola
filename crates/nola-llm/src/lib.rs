// SPDX-License-Identifier: AGPL-3.0-only
//! Unified 5-protocol LLM wire adapters (`OpenAiChat`, `OpenAiResponses`,
//! `AnthropicMessages`, `SiwcResponses`, `Gemini`), bounded SSE decoding with
//! `ReasoningProgressGuard`, full wire privacy redaction, and blocking HTTP
//! client with retries, multi-endpoint fallbacks, and interruptible cancellation.

pub mod adapter;
pub mod anthropic;
pub mod antigravity_acp;
pub mod client;
pub mod gemini;
pub mod image_gen;
mod media_http;
mod media_input;
pub mod openai_chat;
pub mod openai_responses;
pub mod privacy;
pub mod siwc;
pub mod sse;
pub mod video_gen;
mod streaming;
mod transport;
pub use transport::open_cancellable_response;

pub use adapter::{
    adapter_for, audio_format_for_mime, extract_provider_error_message, finalize_response,
    format_tail_reminders, format_user_friendly_llm_error, is_image_input_unsupported_error,
    is_sampling_parameter_unsupported_error, is_supported_audio_mime, is_supported_video_mime, takes_media,
    normalized_wire_reasoning_effort, unreadable_arguments_error, BuiltHttpRequest, LlmError,
    ProtocolMediaLimits, ProviderWireAdapter,
};
pub use antigravity_acp::{
    complete_antigravity_acp, discover_agy_models, resolve_agy_binary, AgyDiscoveredModel,
    AgyProbeStatus, DEFAULT_AGY_ENDPOINT, DEFAULT_AGY_MODEL,
};
pub use client::{is_loopback_url, CallParams, LlmClient, RetryNotice};
pub use image_gen::{GeneratedImage, ImageGenRequest, ImageGenResponse, ReferenceImage};
pub use video_gen::{GeneratedVideo, VideoGenRequest, VideoGenResponse};
pub use media_input::{bound_tool_media, request_has_image_media};
pub use privacy::{
    is_local_or_lan_endpoint, pii_redaction_mode_override, set_pii_redaction_mode_override,
    redacts_pii, should_redact_pii, PiiRedactionModeOverride, PrivacyRedactor, RedactionOptions,
};
pub use sse::{
    ReasoningProgressGuard, SseEvent, SseReader, MAX_SSE_LINE_BYTES,
};
