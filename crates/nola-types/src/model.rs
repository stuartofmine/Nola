// SPDX-License-Identifier: AGPL-3.0-only
//! Structured LLM request, response, continuation, and protocol types.
//!
//! Compile-time KV-cache invariant:
//! `HistoryMessage` has ONLY `User`, `Assistant`, and `Tool` variants — NEVER
//! `System`. Dynamic runtime guidance belongs exclusively in
//! `StructuredModelRequest::ephemeral_tail_reminders`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{ToolModelPayload, ToolSchema};

/// Supported LLM wire protocols (exhaustive across the entire workspace).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelProtocol {
    #[serde(rename = "chat_completions", alias = "openai_chat", alias = "open_ai_chat", alias = "openai-compatible", alias = "openai")]
    OpenAiChat,
    #[serde(rename = "responses", alias = "openai_responses", alias = "open_ai_responses")]
    OpenAiResponses,
    #[serde(rename = "anthropic", alias = "anthropic_messages")]
    AnthropicMessages,
    #[serde(rename = "siwc_responses", alias = "siwc", alias = "chatgpt")]
    SiwcResponses,
    #[serde(rename = "gemini", alias = "google_gemini", alias = "google")]
    Gemini,
    #[serde(rename = "antigravity_acp", alias = "antigravity", alias = "agy_acp", alias = "agy")]
    AntigravityAcp,
}

/// Semantic model tier for subagent and expert execution routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelTier {
    Inherit,
    Fast,
    Balanced,
    Strong,
}

impl ModelTier {
    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "inherit" => Ok(Self::Inherit),
            "fast" => Ok(Self::Fast),
            "balanced" => Ok(Self::Balanced),
            "strong" => Ok(Self::Strong),
            other => Err(format!(
                "invalid model_tier '{other}'; expected one of: inherit, fast, balanced, strong"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Inherit => "inherit",
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Strong => "strong",
        }
    }
}

/// Optional per-call execution target specification for subagent/expert routing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionTargetSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_tier: Option<ModelTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
}

impl ModelProtocol {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAiChat => "chat_completions",
            Self::OpenAiResponses => "responses",
            Self::AnthropicMessages => "anthropic",
            Self::SiwcResponses => "siwc_responses",
            Self::Gemini => "gemini",
            Self::AntigravityAcp => "antigravity_acp",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "chat_completions" | "chat-completions" | "openai_chat" | "openai-chat"
            | "open_ai_chat" | "openai-compatible" | "openai" => Some(Self::OpenAiChat),
            "responses" | "openai_responses" | "openai-responses" | "open_ai_responses" => {
                Some(Self::OpenAiResponses)
            }
            "anthropic" | "anthropic_messages" | "anthropic-messages" | "claude" => {
                Some(Self::AnthropicMessages)
            }
            "siwc_responses" | "siwc-responses" | "siwc" | "chatgpt" => {
                Some(Self::SiwcResponses)
            }
            "gemini" | "google_gemini" | "google-gemini" | "gemini_api" | "gemini-api"
            | "google" => Some(Self::Gemini),
            "antigravity_acp" | "antigravity-acp" | "antigravity" | "agy_acp" | "agy-acp"
            | "agy" => Some(Self::AntigravityAcp),
            _ => None,
        }
    }
}

/// Capabilities declared for a concrete model route (accepts both camelCase and snake_case).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCapabilities {
    /// Runtime-only policy from the selected connection. Never persist it in provider defaults.
    #[serde(skip)]
    pub chat_output_token_field: Option<ChatTokenLimit>,
    #[serde(skip)]
    pub sampling_requires_no_reasoning: bool,
    /// Tokens to think with at low, medium and high effort, for models that take a number.
    #[serde(skip)]
    pub thinking_budgets: Option<[usize; 3]>,
    #[serde(default = "default_true", alias = "tool_calls")]
    pub tool_calls: bool,
    #[serde(default = "default_true", alias = "image_input")]
    pub image_input: bool,
    #[serde(default, alias = "image_generation")]
    pub image_generation: bool,
    #[serde(default, alias = "video_generation")]
    pub video_generation: bool,
    #[serde(default, alias = "native_pdf_input")]
    pub native_pdf_input: bool,
    #[serde(default)]
    pub reasoning: bool,
    #[serde(default, alias = "sampling_parameters")]
    pub sampling_parameters: bool,
    #[serde(default, alias = "stream_reasoning")]
    pub stream_reasoning: bool,
    #[serde(default, alias = "supported_reasoning_levels")]
    pub supported_reasoning_levels: Vec<String>,
    #[serde(default, alias = "supports_reasoning_summary")]
    pub supports_reasoning_summary: bool,
}

fn default_true() -> bool {
    true
}

impl Default for ModelCapabilities {
    fn default() -> Self {
        Self {
            chat_output_token_field: None,
            sampling_requires_no_reasoning: false,
            thinking_budgets: None,
            tool_calls: true,
            image_input: true,
            image_generation: false,
            video_generation: false,
            native_pdf_input: false,
            reasoning: false,
            sampling_parameters: false,
            stream_reasoning: false,
            supported_reasoning_levels: Vec::new(),
            supports_reasoning_summary: false,
        }
    }
}

/// 3-state deterministic seed override:
/// - `Inherit`: retain inherited/route seed
/// - `Clear`: explicitly unset any inherited seed
/// - `Value(v)`: force a specific integer seed
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "mode", content = "value", rename_all = "snake_case")]
pub enum SeedOverride {
    #[default]
    Inherit,
    Clear,
    Value(i64),
}

impl SeedOverride {
    pub fn resolve(self, inherited: Option<i64>) -> Option<i64> {
        match self {
            Self::Inherit => inherited,
            Self::Clear => None,
            Self::Value(v) => Some(v),
        }
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChatTokenLimit {
    MaxTokens,
    MaxCompletionTokens,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolChoice {
    Auto,
    Disabled,
    Required,
    Named(String),
}

/// Optional generation parameters forwarded to compatible LLM wire adapters.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerationParams {
    // These controls are bound to the current tool catalog, never persisted in model defaults.
    #[serde(skip)]
    pub tool_choice: Option<ToolChoice>,
    #[serde(skip)]
    pub parallel_tool_calls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_output_token_field: Option<ChatTokenLimit>,
    #[serde(default, alias = "presence_penalty", skip_serializing_if = "Option::is_none")]
    pub presence_penalty: Option<f64>,
    #[serde(default, alias = "frequency_penalty", skip_serializing_if = "Option::is_none")]
    pub frequency_penalty: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enable_thinking: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<i64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stop: Vec<String>,
    #[serde(default, alias = "top_k", skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    #[serde(
        default,
        alias = "repetition_penalty",
        skip_serializing_if = "Option::is_none"
    )]
    pub repetition_penalty: Option<f32>,
    #[serde(
        default,
        alias = "thinking_budget",
        skip_serializing_if = "Option::is_none"
    )]
    pub thinking_budget: Option<usize>,
    /// When true, Anthropic ephemeral cache breakpoints include `"ttl": "1h"`.
    #[serde(
        default,
        alias = "anthropic_cache_ttl_1h",
        skip_serializing_if = "is_false"
    )]
    pub anthropic_cache_ttl_1h: bool,
}

impl GenerationParams {
    pub fn is_unset(&self) -> bool { *self == Self::default() }

    /// The values of one request, completed with what the person set for the model.
    pub fn for_route(&self, route: &ModelRouteConfig) -> Self {
        let model = &route.generation;
        let budget = || {
            let [low, medium, high] = route.capabilities.thinking_budgets?;
            match route.reasoning_effort.as_deref()?.trim().to_ascii_lowercase().as_str() {
                "minimal" | "low" => Some(low),
                "medium" => Some(medium),
                "high" | "xhigh" | "max" | "ultra" => Some(high),
                _ => None,
            }
        };
        Self {
            tool_choice: self.tool_choice.clone(),
            parallel_tool_calls: self.parallel_tool_calls,
            chat_output_token_field: self.chat_output_token_field.or(model.chat_output_token_field),
            presence_penalty: self.presence_penalty.or(model.presence_penalty),
            frequency_penalty: self.frequency_penalty.or(model.frequency_penalty),
            enable_thinking: self.enable_thinking.or(model.enable_thinking),
            seed: self.seed.or(model.seed),
            stop: if self.stop.is_empty() { model.stop.clone() } else { self.stop.clone() },
            top_k: self.top_k.or(model.top_k),
            repetition_penalty: self.repetition_penalty.or(model.repetition_penalty),
            thinking_budget: self.thinking_budget.or(model.thinking_budget).or_else(budget),
            anthropic_cache_ttl_1h: self.anthropic_cache_ttl_1h || model.anthropic_cache_ttl_1h,
        }
    }
}

/// Concrete model connection & route configuration (`Debug` redacts `api_key`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRouteConfig {
    pub connection_id: String,
    pub endpoint: String,
    pub protocol: ModelProtocol,
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    pub context_window: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_threshold_tokens: Option<usize>,
    pub max_output_tokens: Option<usize>,
    pub temperature: Option<f64>,
    pub top_p: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    #[serde(default)]
    pub capabilities: ModelCapabilities,
    pub reasoning_effort: Option<String>,
    pub prompt_cache_key: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub headers: std::collections::BTreeMap<String, String>,
    /// What the person lets this connection receive, if they chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_tier: Option<crate::DataTrustTier>,
    /// What the person set for this model beyond temperature and top-p.
    /// A value that a request brings itself takes its place.
    #[serde(default, skip_serializing_if = "GenerationParams::is_unset")]
    pub generation: GenerationParams,
}

impl std::fmt::Debug for ModelRouteConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModelRouteConfig")
            .field("connection_id", &self.connection_id)
            .field("endpoint", &self.endpoint)
            .field("protocol", &self.protocol)
            .field("model", &self.model)
            .field("api_key", &if self.api_key.is_empty() { "" } else { "[REDACTED]" })
            .field("context_window", &self.context_window)
            .field("max_output_tokens", &self.max_output_tokens)
            .field("capabilities", &self.capabilities)
            .finish()
    }
}

/// Immutable leading system prompt block (never mutated mid-turn).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrozenSystemBlock {
    pub id: String,
    pub text: String,
}

impl FrozenSystemBlock {
    const SOURCE_PREFIX: &'static str = "conversation_data_source:";

    pub fn from_conversation_source(id: &str, text: String) -> Self {
        Self { id: format!("{}{id}", Self::SOURCE_PREFIX), text }
    }

    pub fn conversation_source_id(&self) -> Option<&str> {
        self.id.strip_prefix(Self::SOURCE_PREFIX)
    }
}

/// Ephemeral per-step runtime reminder (always serialized at the tail as `user`
/// with cache-tail semantics so it NEVER busts the leading system/history KV cache).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeReminder {
    pub tag: String,
    pub text: String,
}

/// Inline media attachment carried by a user or tool message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaAttachment {
    pub mime_type: String,
    pub filename: String,
    pub bytes_base64: String,
    pub sha256: String,
    pub raw_bytes_len: usize,
    /// Additional context retained with this media in Core history only.
    /// Old attachments and ordinary media have no extra serialized fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<DocumentMedia>,
}

/// Limit inline extracted text, including fallbacks for routes without native PDF.
pub const INLINE_DOCUMENT_CHARS: usize = 16_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DocumentMedia {
    /// A source label immediately preceding this particular embedded image.
    ImageCaption(String),
    /// Only used when a physical route cannot receive the PDF.
    TextFallback(String),
}

impl MediaAttachment {
    pub fn image_caption(&self) -> Option<&str> {
        match &self.document {
            Some(DocumentMedia::ImageCaption(caption)) => Some(caption),
            _ => None,
        }
    }
}

/// Structured tool invocation emitted by the model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: Value,
}

/// Opaque per-protocol continuation payload (e.g., Anthropic thinking+signature
/// blocks, OpenAI Responses / SIWC encrypted reasoning & output items).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderContinuation {
    pub protocol: ModelProtocol,
    pub model: String,
    pub response_id: Option<String>,
    pub items: Vec<Value>,
}

/// Conversation history message. Structurally CANNOT be `System`!
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum HistoryMessage {
    User {
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        media: Vec<MediaAttachment>,
    },
    Assistant {
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reasoning: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tool_calls: Vec<ModelToolCall>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        continuation: Option<ProviderContinuation>,
    },
    Tool {
        call_id: String,
        tool_name: String,
        payload: ToolModelPayload,
        is_error: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        media: Vec<MediaAttachment>,
    },
}

/// Structured, cache-safe model request passed into `ProviderWireAdapter`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StructuredModelRequest {
    pub frozen_system_prefix: Vec<FrozenSystemBlock>,
    pub prefix_stable_tools: Vec<ToolSchema>,
    pub history: Vec<HistoryMessage>,
    pub ephemeral_tail_reminders: Vec<RuntimeReminder>,
    pub max_output_tokens: usize,
    /// Optional JSON Schema enforcement for `--json-schema` structured output.
    pub json_schema: Option<Value>,
}

/// Canonical finish reason normalized identically across all 4 wire protocols.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelStopReason {
    Stop,
    ToolCalls,
    OutputLimit,
    ContentFilter,
}

/// Normalized token and prompt-cache usage.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    #[serde(default)]
    pub reasoning_tokens: u64,
    #[serde(default)]
    pub usage_reported: bool,
}

impl TokenUsage {
    pub fn accumulate(&mut self, step: &Self) {
        self.input_tokens = self.input_tokens.saturating_add(step.input_tokens);
        self.output_tokens = self.output_tokens.saturating_add(step.output_tokens);
        self.cache_read_tokens = self.cache_read_tokens.saturating_add(step.cache_read_tokens);
        self.cache_write_tokens = self.cache_write_tokens.saturating_add(step.cache_write_tokens);
        self.reasoning_tokens = self.reasoning_tokens.saturating_add(step.reasoning_tokens);
        self.usage_reported |= step.usage_reported;
    }

    pub fn prompt_tokens(&self, input_excludes_cache: bool) -> u64 {
        if input_excludes_cache || self.cache_read_tokens > self.input_tokens || self.cache_write_tokens > 0 {
            self.input_tokens.saturating_add(self.cache_read_tokens).saturating_add(self.cache_write_tokens)
        } else {
            self.input_tokens
        }
    }

    pub fn cache_hit_rate_bps_normalized(&self, input_excludes_cache: bool) -> Option<u32> {
        let input = self.prompt_tokens(input_excludes_cache);
        if input == 0 || (!self.usage_reported && self.cache_read_tokens == 0) {
            return None;
        }
        Some(((self.cache_read_tokens as u128 * 10_000) / input as u128).min(10_000) as u32)
    }
}

/// Normalized response produced by any `ProviderWireAdapter`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizedModelResponse {
    pub response_id: Option<String>,
    pub response_model: Option<String>,
    pub content: String,
    pub reasoning: Option<String>,
    pub tool_calls: Vec<ModelToolCall>,
    pub stop_reason: ModelStopReason,
    pub usage: TokenUsage,
    pub continuation: Option<ProviderContinuation>,
}

/// Incremental streaming event emitted while decoding a model response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum ModelStreamDelta {
    Text(String),
    Reasoning(String),
    ToolCallStart { call_id: String, name: String },
    ToolCallArgsDelta { call_id: String, delta: String },
    /// An external agent started a tool of its own. Progress only: the result
    /// stays with that agent and there is nothing for the engine to run.
    HostedToolStarted { name: String },
}
