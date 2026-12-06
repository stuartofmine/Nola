// SPDX-License-Identifier: Apache-2.0
//! Core Agent Loop Runner:
//! - Immutable `frozen_system_prefix` built ONCE on Turn 0
//! - Prefix-stable tool catalog with tail-only deferred tool activation
//! - Parallel read-only tool batches (up to 12) + sequential mutating tools
//! - Automatic `nola-store` session + event + `--resume` policy persistence
//! - Clean `OutputLimit` continuation + cancellation + `--json-schema` validation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};

use nola_llm::{adapter_for, CallParams, LlmClient, LlmError, RetryNotice};
use nola_store::{
    bilingual_jaccard, extract_bilingual_terms, EventPage, Store, StoreError,
    DEFAULT_MAX_EVENTS_PER_SCOPE,
};
use nola_tools::{CodeModeDispatcher, ToolContext, ToolRegistry};
use nola_types::{
    estimate_request_tokens, estimate_text_tokens, halve_context_window_on_overflow,
    is_context_overflow_message, new_id, next_context_window_on_overflow, now_ms,
    resolve_context_window, sha256_hex, ContentVersion, ContextBudget, FrozenSystemBlock, GenerationParams, HistoryMessage,
    HookDecision, HookEvent, HostCapabilities, MediaAttachment, MemoryItem, ModelProtocol,
    ModelRouteConfig, ModelStopReason, ModelStreamDelta, NormalizedModelResponse, ResourceEffect,
    ResourceOperation, RuntimeReminder, Session, StructuredModelRequest, TokenUsage,
    ToolExecutionResult, ToolModelPayload, VersionTransition, DEFAULT_CONTEXT_WINDOW_TOKENS,
    MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

use crate::catalog::{ForceToolSet, ToolCatalog};
use crate::compaction::{
    compact_history_budgeted, compact_history_force, compact_history_with_flush,
    CompactionLoopBreaker,
};
use crate::hooks::HookRunner;
use crate::loop_guard::{LoopGuard, LoopGuardVerdict};
use crate::middleware::{ApprovalCallback, MiddlewareOutcome, ToolExecutionMiddleware};
use crate::planning::is_plan_mode;
use crate::policy::EffectivePolicy;

const MAX_PARALLEL_READ_TOOLS: usize = 12;
const MAX_CONSECUTIVE_OUTPUT_LIMITS: usize = 5;
const MAX_CONSECUTIVE_EMPTY_RESPONSES: usize = 3;
const MAX_ACTIVE_TOOL_MEDIA_ATTACHMENTS: usize = 3;
const MAX_DYNAMIC_OVERFLOW_HALVINGS: usize = 6;

#[derive(Debug, Error)]
pub enum AgentError {
    #[error("llm error: {0}")]
    Llm(#[from] LlmError),
    #[error("store error: {0}")]
    Store(#[from] StoreError),
    #[error("corrupted or incompatible session state for '{session_id}': {reason}")]
    CorruptedSessionState { session_id: String, reason: String },
    #[error("concurrent session update conflict for '{session_id}': {reason}")]
    ConcurrentSessionConflict { session_id: String, reason: String },
    #[error("schema validation error: {0}")]
    SchemaValidation(String),
    #[error("cancelled")]
    Cancelled,
}

impl AgentError {
    /// Human-friendly, actionable error message safe for CLI, TUI, and Web UI display.
    pub fn user_friendly_message(&self) -> String {
        match self {
            AgentError::Llm(err) => err.user_friendly_message(),
            AgentError::Store(err) => format!("Storage error: {err}"),
            AgentError::CorruptedSessionState { session_id, reason } => {
                format!("Saved state for session '{session_id}' is unreadable: {reason}")
            }
            AgentError::ConcurrentSessionConflict { session_id, .. } => format!(
                "Session '{session_id}' was updated concurrently by another client; stopped to avoid overwriting newer turns. Reload and retry."
            ),
            AgentError::SchemaValidation(msg) => format!("Output schema validation failed: {msg}"),
            AgentError::Cancelled => "Turn cancelled.".to_string(),
        }
    }
}

impl From<&AgentError> for nola_types::CanonicalError {
    fn from(err: &AgentError) -> Self {
        use nola_types::{CanonicalError, ErrorCategory, RecoveryAction};

        match err {
            AgentError::Llm(llm_err) => CanonicalError::from(llm_err),
            AgentError::Store(store_err) => CanonicalError::from(store_err),
            AgentError::CorruptedSessionState { session_id, reason } => CanonicalError::new(
                "corrupted_session_state",
                ErrorCategory::Storage,
                err.user_friendly_message(),
            )
            .with_recovery_action(RecoveryAction::RefreshState)
            .with_debug_detail(format!("session_id={session_id}: {reason}"))
            .with_metadata("session_id", json!(session_id)),
            AgentError::ConcurrentSessionConflict { session_id, reason } => CanonicalError::new(
                "revision_conflict",
                ErrorCategory::Conflict,
                err.user_friendly_message(),
            )
            .with_recovery_action(RecoveryAction::RefreshState)
            .with_debug_detail(format!("session_id={session_id}: {reason}"))
            .with_metadata("session_id", json!(session_id)),
            AgentError::SchemaValidation(msg) => CanonicalError::new(
                "schema_validation_failed",
                ErrorCategory::Validation,
                err.user_friendly_message(),
            )
            .with_recovery_action(RecoveryAction::EditAndRetry)
            .with_debug_detail(msg.clone()),
            AgentError::Cancelled => {
                CanonicalError::new("cancelled", ErrorCategory::Cancelled, err.user_friendly_message())
                    .with_recovery_action(RecoveryAction::None)
            }
        }
    }
}

impl From<AgentError> for nola_types::CanonicalError {
    fn from(err: AgentError) -> Self {
        Self::from(&err)
    }
}

/// Trait abstracting LLM execution (production uses `HttpModelCaller`; tests inject mocks).
pub trait ModelCaller: Send + Sync {
    /// Resolve an expert selection using the host catalog. Custom callers can use
    /// wire model names within their single connection.
    fn expert_route(&self, _store: &Store, parent: &ModelRouteConfig, selection: &str) -> Result<ModelRouteConfig, String> {
        let mut route = parent.clone();
        route.model = selection.to_owned();
        Ok(route)
    }

    /// Unknown destinations, including loopback proxies, may transmit data externally.
    fn discloses_externally(&self, _route: &ModelRouteConfig) -> bool { true }

    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError>;

    /// Execute a model request with Wave-1 `CallParams` (cooperative cancellation,
    /// multi-endpoint fallbacks, generation overrides, and repetitive-reasoning stream reset).
    fn call_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        call_params: &CallParams,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        if call_params
            .cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Relaxed))
        {
            return Err(LlmError::Cancelled);
        }
        self.call(route, req, stream, on_delta)
    }
}

/// Alias matching callers referring to the concrete `LlmClient`-backed `ModelCaller`.
pub type LlmClientModelCaller = HttpModelCaller;

pub type ExpertRouteResolver = fn(&Store, &ModelRouteConfig, &str) -> Result<ModelRouteConfig, String>;

/// Production `ModelCaller` backed by `nola-llm::LlmClient`.
pub struct HttpModelCaller {
    expert_resolver: Option<ExpertRouteResolver>,
    client: LlmClient,
    verified_local: Option<fn(&ModelRouteConfig) -> bool>,
    fallbacks: Vec<ModelRouteConfig>,
    generation: GenerationParams,
    on_retry: Option<Arc<dyn Fn(RetryNotice) + Send + Sync>>,
}

impl HttpModelCaller {
    pub fn new(timeout_secs: u64) -> Result<Self, LlmError> {
        Ok(Self {
            client: LlmClient::new(timeout_secs)?,
            verified_local: None,
            expert_resolver: None,
            fallbacks: Vec::new(),
            generation: GenerationParams::default(),
            on_retry: None,
        })
    }

    pub fn from_client(client: LlmClient) -> Self {
        Self {
            client,
            verified_local: None,
            expert_resolver: None,
            fallbacks: Vec::new(),
            generation: GenerationParams::default(),
            on_retry: None,
        }
    }

    pub fn with_expert_route_resolver(mut self, resolver: ExpertRouteResolver) -> Self {
        self.expert_resolver = Some(resolver);
        self
    }

    pub fn with_local_runtime_verifier(mut self, verify: fn(&ModelRouteConfig) -> bool) -> Self {
        self.verified_local = Some(verify);
        self
    }

    pub fn with_fallbacks(mut self, fallbacks: Vec<ModelRouteConfig>) -> Self {
        self.fallbacks = fallbacks;
        self
    }

    pub fn with_generation(mut self, generation: GenerationParams) -> Self {
        self.generation = generation;
        self
    }

    pub fn with_retry_notice<F>(mut self, on_retry: F) -> Self
    where
        F: Fn(RetryNotice) + Send + Sync + 'static,
    {
        self.on_retry = Some(Arc::new(on_retry));
        self
    }

    pub fn client(&self) -> &LlmClient {
        &self.client
    }
}

impl ModelCaller for HttpModelCaller {
    fn expert_route(&self, store: &Store, parent: &ModelRouteConfig, selection: &str) -> Result<ModelRouteConfig, String> {
        match self.expert_resolver {
            Some(resolve) => resolve(store, parent, selection),
            None if selection == parent.model => Ok(parent.clone()),
            None => Err(format!("unresolved expert model: {selection}")),
        }
    }

    fn discloses_externally(&self, route: &ModelRouteConfig) -> bool {
        let Some(local) = self.verified_local else { return true };
        !(local(route) && self.fallbacks.iter().all(local))
    }

    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let params = CallParams {
            generation: self.generation.clone(),
            fallbacks: self.fallbacks.clone(),
            on_retry: self.on_retry.clone(),
            ..Default::default()
        };
        self.client
            .complete_with_call_params(route, req, &params, stream, on_delta)
    }

    fn call_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        call_params: &CallParams,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let mut effective = call_params.clone();
        if effective.fallbacks.is_empty() && !self.fallbacks.is_empty() {
            effective.fallbacks = self.fallbacks.clone();
        }
        if effective.generation == GenerationParams::default()
            && self.generation != GenerationParams::default()
        {
            effective.generation = self.generation.clone();
        }
        if effective.on_retry.is_none() && self.on_retry.is_some() {
            effective.on_retry = self.on_retry.clone();
        }
        self.client
            .complete_with_call_params(route, req, &effective, stream, on_delta)
    }
}

/// Live NDJSON-serializable event emitted during an agent turn (for CLI `--json`, TUI, Web SSE).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    SessionStarted {
        session_id: String,
        model: String,
    },
    TextDelta {
        delta: String,
    },
    ReasoningDelta {
        delta: String,
    },
    /// Emitted when a mid-stream retry or fallback switch discards previously streamed deltas
    /// for the current step so clients clear partial buffers instead of concatenating duplicates.
    StreamReset,
    ToolStarted {
        call_id: String,
        name: String,
        arguments: Value,
    },
    ToolFinished {
        call_id: String,
        name: String,
        is_error: bool,
        summary: String,
        effects: Vec<ResourceEffect>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        full_output_ref: Option<String>,
    },
    Compacted {
        tokens_before: usize,
        tokens_after: usize,
        micro_tools: usize,
        summary_messages: usize,
    },
    TurnCompleted {
        session_id: String,
        steps: usize,
        usage: TokenUsage,
        final_text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<String>,
    },
}

/// Configuration for a single `AgentEngine::run` execution.
pub struct AgentRunConfig {
    pub session_id: Option<String>,
    pub resume: bool,
    pub route: ModelRouteConfig,
    pub frozen_system_blocks: Vec<FrozenSystemBlock>,
    pub host_capabilities: HostCapabilities,
    pub policy: EffectivePolicy,
    pub hooks: HookRunner,
    pub approval: Option<ApprovalCallback>,
    /// 0 means unlimited iterations (supports Harbor/Terminal-Bench unlimited-step runs!).
    pub max_steps: usize,
    pub force_tool_set: ForceToolSet,
    pub stream: bool,
    pub json_schema: Option<Value>,
    pub cancel: Arc<AtomicBool>,
    pub auto_recall_memory: bool,
    pub inbox: Option<Arc<Mutex<Vec<String>>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModifiedFileRecord {
    pub uri: String,
    pub operation: ResourceOperation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<ContentVersion>,
    pub last_modified_step: usize,
    pub verified_after_edit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationCheckRecord {
    pub step: usize,
    pub tool_name: String,
    pub summary: String,
    pub passed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VerificationSummary {
    pub modified_files: Vec<ModifiedFileRecord>,
    pub verification_checks: Vec<VerificationCheckRecord>,
    pub all_modified_verified: bool,
}

#[derive(Debug, Default)]
struct VerificationClosureTracker {
    modified: BTreeMap<String, ModifiedFileRecord>,
    checks: Vec<VerificationCheckRecord>,
    mutation_seq: usize,
    last_mutation_seq: BTreeMap<String, usize>,
    last_passing_check_seq: Option<usize>,
}

impl VerificationClosureTracker {
    fn record_effects(&mut self, step: usize, effects: &[ResourceEffect]) {
        for eff in effects {
            if !eff.transition.changed() {
                continue;
            }
            self.mutation_seq += 1;
            let version = match &eff.transition {
                VersionTransition::Created { after }
                | VersionTransition::Modified { after, .. } => Some(after.clone()),
                VersionTransition::Deleted { before } => Some(before.clone()),
                VersionTransition::Unchanged { version } => Some(version.clone()),
                VersionTransition::Unobservable { .. } => None,
            };
            self.last_mutation_seq
                .insert(eff.uri.clone(), self.mutation_seq);
            self.modified.insert(
                eff.uri.clone(),
                ModifiedFileRecord {
                    uri: eff.uri.clone(),
                    operation: eff.operation.clone(),
                    version,
                    last_modified_step: step,
                    verified_after_edit: false,
                },
            );
        }
    }

    fn record_tool_outcome(
        &mut self,
        step: usize,
        tool_name: &str,
        args: &Value,
        result: &ToolExecutionResult,
    ) {
        self.record_effects(step, &result.effects);
        let is_verification_tool = matches!(
            tool_name,
            "bash" | "pty_exec" | "lsp_diagnostics"
        ) || (tool_name == "git"
            && matches!(
                args.get("action").and_then(|v| v.as_str()).unwrap_or(""),
                "status" | "diff"
            ));
        if is_verification_tool && !self.modified.is_empty() {
            let passed = !result.is_error;
            self.mutation_seq += 1;
            if passed {
                self.last_passing_check_seq = Some(self.mutation_seq);
            }
            self.checks.push(VerificationCheckRecord {
                step,
                tool_name: tool_name.to_string(),
                summary: result.payload.ui_summary().chars().take(180).collect(),
                passed,
            });
        }
    }

    fn finalize(&self) -> Option<VerificationSummary> {
        if self.modified.is_empty() && self.checks.is_empty() {
            return None;
        }
        let mut files: Vec<ModifiedFileRecord> = self
            .modified
            .values()
            .cloned()
            .map(|mut rec| {
                let mod_seq = self.last_mutation_seq.get(&rec.uri).copied().unwrap_or(0);
                rec.verified_after_edit = self
                    .last_passing_check_seq
                    .is_some_and(|chk_seq| chk_seq > mod_seq);
                rec
            })
            .collect();
        files.sort_by(|a, b| a.uri.cmp(&b.uri));
        let all_modified_verified = files.iter().all(|f| f.verified_after_edit);
        Some(VerificationSummary {
            modified_files: files,
            verification_checks: self.checks.clone(),
            all_modified_verified,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRunResult {
    pub session_id: String,
    pub final_text: String,
    pub steps: usize,
    pub usage: TokenUsage,
    pub effects: Vec<ResourceEffect>,
    pub cancelled: bool,
    /// Why the loop stopped early (e.g. `"max_steps"`); `None` for a natural completion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<VerificationSummary>,
}

fn default_token_calibration() -> f64 {
    1.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedSessionState {
    history: Vec<HistoryMessage>,
    policy: EffectivePolicy,
    activated_tools: Vec<String>,
    #[serde(default)]
    usage: TokenUsage,
    #[serde(default)]
    revision: u64,
    #[serde(default = "default_token_calibration")]
    token_calibration: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effective_context_window: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effective_context_model: Option<String>,
}

/// Borrowed view used when serializing `session_state:{id}` so `persist_state`
/// never deep-clones the entire conversation `history`, `policy`, or `activated_tools`.
#[derive(Serialize)]
struct PersistedSessionStateRef<'a> {
    history: &'a [HistoryMessage],
    policy: &'a EffectivePolicy,
    activated_tools: &'a [String],
    usage: &'a TokenUsage,
    revision: u64,
    token_calibration: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_context_window: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_context_model: Option<&'a str>,
}

/// Lightweight projection for `load_session_usage` that skips deserializing `history`.
#[derive(Deserialize)]
struct PersistedSessionUsageOnly {
    #[serde(default)]
    usage: TokenUsage,
}

/// Deterministic workspace-scoped memory namespace (`ws:<16-hex-sha256>`).
/// Canonicalizes `workspace_root` first so symlink aliases (e.g. `/var` vs `/private/var` on macOS)
/// always resolve to the exact same namespace.
pub fn workspace_memory_namespace(workspace_root: &Path) -> String {
    let canonical = std::fs::canonicalize(workspace_root)
        .unwrap_or_else(|_| workspace_root.to_path_buf());
    let digest = sha256_hex(canonical.to_string_lossy().as_bytes());
    format!("ws:{}", &digest[..16])
}

/// Load cumulative persisted `TokenUsage` for a conversation/session.
pub fn load_session_usage(store: &Store, session_id: &str) -> TokenUsage {
    let state_key = format!("session_state:{session_id}");
    store
        .get_kv(&state_key)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value::<PersistedSessionUsageOnly>(v).ok())
        .map(|s| s.usage)
        .unwrap_or_default()
}

/// Immediately compact `session_state:{session_id}` on disk (using an LLM summarizer when
/// `llm` & `route` are provided, falling back to deterministic ledger compaction otherwise),
/// persist the compacted state, and append a `compaction_marker` event.
pub fn compact_session_now(
    store: &Store,
    llm: Option<&LlmClient>,
    route: Option<&ModelRouteConfig>,
    session_id: &str,
) -> Result<Value, String> {
    let state_key = format!("session_state:{session_id}");
    let Some(raw_state) = store.get_kv(&state_key).map_err(|e| e.to_string())? else {
        let summary = "No persisted messages to compact.".to_string();
        let _ = store.append_event(
            session_id,
            "compaction_marker",
            json!({
                "conversation_id": session_id,
                "before_messages": 0,
                "after_messages": 0,
                "summary": &summary,
            }),
            DEFAULT_MAX_EVENTS_PER_SCOPE,
        );
        return Ok(json!({
            "ok": true,
            "conversation_id": session_id,
            "before_messages": 0,
            "after_messages": 0,
            "summary": summary,
        }));
    };

    let mut state: PersistedSessionState = serde_json::from_value(raw_state)
        .map_err(|e| format!("invalid persisted session state for '{session_id}': {e}"))?;
    let before_messages = state.history.len();
    let budget = match route {
        Some(r) => {
            let configured =
                resolve_context_window((r.context_window >= 512).then_some(r.context_window));
            let effective = state
                .effective_context_window
                .filter(|&w| w >= MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS && w < configured)
                .filter(|_| {
                    state
                        .effective_context_model
                        .as_deref()
                        .is_none_or(|m| m == r.model)
                })
                .unwrap_or(configured);
            ContextBudget::for_window(effective, r.capabilities.reasoning)
                .with_explicit_output_limit(r.max_output_tokens)
                .with_explicit_compact_threshold(r.compact_threshold_tokens)
        }
        None => ContextBudget::for_window(
            state
                .effective_context_window
                .filter(|&w| w >= MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS)
                .unwrap_or(DEFAULT_CONTEXT_WINDOW_TOKENS),
            false,
        ),
    };

    let report = if let (Some(client), Some(r)) = (llm, route) {
        let summarizer = |slice: &[HistoryMessage], limit| -> Option<String> {
            summarize_history_with_llm_client(client, r, slice, limit)
        };
        compact_history_budgeted(&mut state.history, budget, 0, &summarizer, true)
    } else {
        compact_history_force(&mut state.history, budget, 0, None)
    };

    let after_messages = state.history.len();
    let summary = extract_compacted_summary(&state.history).unwrap_or_else(|| {
        format!(
            "Compacted {before_messages} message(s) into {after_messages} message(s) (saved {} tokens).",
            report.saved_tokens()
        )
    });

    let expected_rev = state.revision;
    state.revision = expected_rev.saturating_add(1);
    let persisted = serde_json::to_value(&state)
        .map_err(|e| format!("failed to serialize compacted session state: {e}"))?;
    let committed = store
        .set_kv_cas_json_revision(&state_key, &persisted, Some(expected_rev))
        .map_err(|e| e.to_string())?;
    if !committed {
        return Err(format!(
            "concurrent session update conflict while compacting '{session_id}' (expected revision {expected_rev})"
        ));
    }
    let _ = store.append_event(
        session_id,
        "compaction_marker",
        json!({
            "conversation_id": session_id,
            "before_messages": before_messages,
            "after_messages": after_messages,
            "tokens_before": report.tokens_before,
            "tokens_after": report.tokens_after,
            "summary": &summary,
        }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );

    Ok(json!({
        "ok": true,
        "conversation_id": session_id,
        "before_messages": before_messages,
        "after_messages": after_messages,
        "tokens_before": report.tokens_before,
        "tokens_after": report.tokens_after,
        "summary": summary,
    }))
}

pub type SourceDeliveryCheck = fn(&Store, &str, &str, bool) -> Result<bool, StoreError>;

pub struct AgentEngine {
    check_source: Option<SourceDeliveryCheck>,
    store: Store,
    registry: Arc<ToolRegistry>,
    caller: Arc<dyn ModelCaller>,
}

impl AgentEngine {
    pub fn new(store: Store, registry: Arc<ToolRegistry>, caller: Arc<dyn ModelCaller>) -> Self {
        Self {
            store,
            registry,
            caller,
            check_source: None,
        }
    }

    pub fn with_source_delivery_check(mut self, check: SourceDeliveryCheck) -> Self {
        self.check_source = Some(check);
        self
    }

    pub fn registry(&self) -> &Arc<ToolRegistry> {
        &self.registry
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn run(
        &self,
        ctx: &ToolContext,
        user_prompt: &str,
        cfg: AgentRunConfig,
        on_event: impl FnMut(AgentEvent),
    ) -> Result<AgentRunResult, AgentError> {
        self.run_with_media(ctx, user_prompt, Vec::new(), cfg, on_event)
    }

    pub fn run_with_media(
        &self,
        ctx: &ToolContext,
        user_prompt: &str,
        user_media: Vec<MediaAttachment>,
        cfg: AgentRunConfig,
        on_event: impl FnMut(AgentEvent),
    ) -> Result<AgentRunResult, AgentError> {
        self.run_identified(ctx, user_prompt, user_media, cfg, None, on_event)
    }

    /// A host run identity scopes late cancellation deliveries to their original turn.
    pub fn run_identified(
        &self,
        ctx: &ToolContext,
        user_prompt: &str,
        user_media: Vec<MediaAttachment>,
        mut cfg: AgentRunConfig,
        run_id: Option<&str>,
        on_event: impl FnMut(AgentEvent),
    ) -> Result<AgentRunResult, AgentError> {
        let session_id = cfg.session_id.get_or_insert_with(new_id).clone();
        // Recompute on resume, but keep a stable prefix throughout this run.
        cfg.frozen_system_blocks.retain(|block| block.id != "host_calendar");
        cfg.frozen_system_blocks.push(FrozenSystemBlock {
            id: "host_calendar".into(),
            text: format!("Host local date: {}. Resolve relative dates against this date. Distinguish a source's publication date from the date of this request.",
                chrono::Local::now().format("%Y-%m-%d (%:z)")),
        });
        let started_at = now_ms();
        let cancel = Arc::clone(&cfg.cancel);
        let session_key = format!("cancel_requested:{session_id}");
        let run_key = run_id.map(|id| format!("cancel_requested_run:{session_id}:{id}"));
        let check = || {
            poll_store_cancel_flag(&self.store, &session_key, &cancel, started_at, run_id)
                || run_key
                    .as_ref()
                    .is_some_and(|key| poll_store_cancel_flag(&self.store, key, &cancel, 0, run_id))
        };
        check();
        // A host command may arrive from another process during a blocking model or tool call.
        std::thread::scope(|scope| {
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let cancel = &cancel;
            scope.spawn(move || {
                while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) =
                    wait.recv_timeout(std::time::Duration::from_millis(250))
                {
                    if cancel.load(Ordering::Acquire) || check() {
                        break;
                    }
                }
            });
            let result = self.run_session(
                ctx,
                user_prompt,
                user_media,
                cfg,
                on_event,
                &session_id,
                started_at,
            );
            drop(done);
            result
        })
    }

    fn run_session(
        &self,
        ctx: &ToolContext,
        user_prompt: &str,
        user_media: Vec<MediaAttachment>,
        cfg: AgentRunConfig,
        mut on_event: impl FnMut(AgentEvent),
        session_id: &str,
        now: i64,
    ) -> Result<AgentRunResult, AgentError> {
        let session_id = session_id.to_owned();
        let disclosure_caller = Arc::clone(&self.caller);
        let disclosure_route = cfg.route.clone();
        let run_ctx = ctx
            .clone()
            .with_route_disclosure(move || disclosure_caller.discloses_externally(&disclosure_route))
            .with_session_id(session_id.clone())
            .with_cancel(Arc::clone(&cfg.cancel));


        // Restore history + EffectivePolicy + activated tools + cumulative usage when resuming!
        // Preserve stricter User/CliOverride rules and network restrictions from the new invocation.
        let state_key = format!("session_state:{session_id}");
        let mut active_policy = cfg.policy.clone();
        let mut catalog = ToolCatalog::build_initial(
            &self.registry,
            cfg.host_capabilities,
            cfg.force_tool_set,
        );
        let mut session_usage = TokenUsage::default();
        let mut state_revision: u64 = 0;
        let mut persisted_token_calibration: f64 = 1.0;
        let configured_context_window = resolve_context_window(
            (cfg.route.context_window >= 512).then_some(cfg.route.context_window),
        );
        let mut learned_context_window: Option<usize> = None;
        let mut history: Vec<HistoryMessage> = if cfg.resume {
            if let Some(val) = self.store.get_kv(&state_key)? {
                match serde_json::from_value::<PersistedSessionState>(val) {
                    Ok(saved) => {
                        let mut merged_policy = saved.policy;
                        // Always honor the caller's explicit current permission profile and workspace
                        // trust (so switching between Cautious <-> AllowAll in the composer or CLI
                        // immediately takes effect on the next turn), while retaining stricter
                        // User/CliOverride rules and network restrictions.
                        merged_policy.profile = cfg.policy.profile;
                        merged_policy.workspace_trusted = cfg.policy.workspace_trusted;
                        merged_policy.plan_mode = cfg.policy.plan_mode;
                        merged_policy.network_allowed =
                            merged_policy.network_allowed && cfg.policy.network_allowed;
                        // Reload allowed targets from current configuration and explicit grants.
                        // An older saved policy may include a one-time approval as an Allow rule.
                        merged_policy
                            .rules
                            .retain(|r| r.action != nola_types::PermissionAction::Allow);
                        for r in &cfg.policy.rules {
                            if !merged_policy.rules.contains(r) {
                                merged_policy.rules.push(r.clone());
                            }
                        }
                        active_policy = merged_policy;
                        catalog.restore_activated(&saved.activated_tools, &self.registry);
                        session_usage = saved.usage;
                        state_revision = saved.revision;
                        if saved.token_calibration.is_finite() {
                            persisted_token_calibration = saved.token_calibration.clamp(1.0, 2.5);
                        }
                        if let Some(saved_window) = saved
                            .effective_context_window
                            .filter(|&w| {
                                w >= MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS
                                    && w < configured_context_window
                            })
                            .filter(|_| {
                                saved
                                    .effective_context_model
                                    .as_deref()
                                    .is_none_or(|m| m == cfg.route.model)
                            })
                        {
                            learned_context_window = Some(saved_window);
                        }
                        saved.history
                    }
                    Err(err) => {
                        return Err(AgentError::CorruptedSessionState {
                            session_id: session_id.clone(),
                            reason: format!(
                                "stored state at '{state_key}' failed to deserialize ({err}); refusing to reset or overwrite existing session data"
                            ),
                        });
                    }
                }
            } else {
                Vec::new()
            }
        } else {
            if let Some(val) = self.store.get_kv(&state_key)? {
                state_revision = val
                    .get("revision")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(0);
            }
            Vec::new()
        };

        let existing_session = self.store.get_session(&session_id)?;
        let existing_created = existing_session
            .as_ref()
            .map(|s| s.created_at_ms)
            .unwrap_or(now);
        let is_placeholder_title = |t: &str| -> bool {
            let trimmed = t.trim();
            trimmed.is_empty() || matches!(trimmed, "New Conversation" | "新对话" | "新對話")
        };
        let default_title = || -> String {
            user_prompt
                .lines()
                .next()
                .unwrap_or("New Session")
                .chars()
                .take(80)
                .collect()
        };
        let title: String = if cfg.resume {
            existing_session
                .as_ref()
                .map(|s| s.title.clone())
                .filter(|t| !is_placeholder_title(t))
                .unwrap_or_else(default_title)
        } else {
            default_title()
        };
        let workspace_root: String = if cfg.resume {
            existing_session
                .as_ref()
                .map(|s| s.workspace_root.clone())
                .filter(|w| !w.trim().is_empty())
                .unwrap_or_else(|| run_ctx.workspace_root.display().to_string())
        } else {
            run_ctx.workspace_root.display().to_string()
        };
        self.store.upsert_session(&Session {
            id: session_id.clone(),
            title,
            workspace_root,
            model_connection: Some(cfg.route.connection_id.clone()),
            model_id: Some(cfg.route.model.clone()),
            created_at_ms: existing_created,
            updated_at_ms: now,
        })?;

        if cfg.resume {
            sanitize_history_media_for_route(&mut history, &cfg.route);
        }

        self.emit_and_persist(
            &session_id,
            AgentEvent::SessionStarted {
                session_id: session_id.clone(),
                model: cfg.route.model.clone(),
            },
            &mut on_event,
        );

        // Append new user message (preserving any multimodal image/media attachments)
        history.push(HistoryMessage::User {
            content: user_prompt.to_string(),
            media: user_media,
        });

        // Reload active durable session/workspace permission grants & sync Plan Mode from store
        active_policy.apply_durable_grants(&self.store, &session_id, &run_ctx.workspace_root);
        if self
            .store
            .get_kv(&format!("plan_mode:{session_id}"))
            .ok()
            .flatten()
            .is_some()
        {
            active_policy.plan_mode = is_plan_mode(&self.store, &session_id);
        }

        let mut mw_builder = ToolExecutionMiddleware::new(active_policy.clone(), cfg.hooks, cfg.approval)
            .with_persistence(self.store.clone(), session_id.clone());
        if session_id.starts_with("sub_") {
            if let Ok(chain) = nola_store::conversation_access::lineage(&self.store, &session_id) {
                if let Some(parent_sid) = chain.get(1) {
                    mw_builder = mw_builder.with_parent_session(parent_sid.clone());
                }
            }
        }
        let middleware = Arc::new(mw_builder);

        // Wire QuickJS `code_exec` host tool proxy through `ToolExecutionMiddleware` + `ToolRegistry`
        // so `tools.<name>(args)` executes under full policy, Plan Mode, and hook enforcement!
        let nested_effects: Arc<Mutex<Vec<ResourceEffect>>> = Arc::new(Mutex::new(Vec::new()));
        let nested_reminders: Arc<Mutex<Vec<RuntimeReminder>>> = Arc::new(Mutex::new(Vec::new()));
        let live_workspace: Arc<RwLock<PathBuf>> =
            Arc::new(RwLock::new(run_ctx.workspace_root.clone()));
        let base_inner_ctx = run_ctx.clone();
        let code_mode_dispatcher: CodeModeDispatcher = {
            let reg = Arc::clone(&self.registry);
            let mw = Arc::clone(&middleware);
            let eff_buf = Arc::clone(&nested_effects);
            let rem_buf = Arc::clone(&nested_reminders);
            let ws_lock = Arc::clone(&live_workspace);
            Arc::new(move |tool_name: &str, args: Value| -> Result<Value, String> {
                let mut inner_ctx = base_inner_ctx.clone();
                inner_ctx.workspace_root = ws_lock
                    .read()
                    .map(|guard| guard.clone())
                    .unwrap_or_else(|poisoned| poisoned.into_inner().clone());
                let outcome = mw.execute(&reg, &inner_ctx, tool_name, args);
                if !outcome.reminders.is_empty() {
                    if let Ok(mut buf) = rem_buf.lock() {
                        buf.extend(outcome.reminders);
                    }
                }
                if !outcome.result.effects.is_empty() {
                    if let Ok(mut buf) = eff_buf.lock() {
                        buf.extend(outcome.result.effects.clone());
                    }
                }
                if outcome.result.is_error {
                    Err(outcome.result.payload.to_model_string())
                } else {
                    Ok(outcome.result.payload.to_model_value())
                }
            })
        };
        let available_tool_names: Vec<String> = self
            .registry
            .all_specs()
            .into_iter()
            .map(|s| s.schema.name)
            .filter(|n| n != "code_exec")
            .collect();
        let mut run_ctx =
            run_ctx.with_code_mode_dispatcher(code_mode_dispatcher, available_tool_names);

        let mut effective_context_window =
            learned_context_window.unwrap_or(configured_context_window);
        let mut budget = ContextBudget::for_window(
            effective_context_window,
            cfg.route.capabilities.reasoning,
        )
        .with_explicit_output_limit(cfg.route.max_output_tokens)
        .with_explicit_compact_threshold(cfg.route.compact_threshold_tokens);

        let mut loop_guard = LoopGuard::default();
        let mut compaction_breaker = CompactionLoopBreaker::default();
        let mut verification_tracker = VerificationClosureTracker::default();
        let mut pending_reminders: Vec<RuntimeReminder> = Vec::new();
        // Run SessionStart lifecycle hooks
        let start_payload = json!({
            "session_id": session_id,
            "model": cfg.route.model,
            "resume": cfg.resume,
        });
        for dec in middleware.hooks.run_event_cancellable(
            HookEvent::SessionStart,
            "session",
            &start_payload,
            run_ctx.cancel.as_deref(),
        ) {
            match dec {
                HookDecision::InjectContext { text } => {
                    pending_reminders.push(RuntimeReminder {
                        tag: "session_start_hook".into(),
                        text,
                    });
                }
                HookDecision::Block { reason } => {
                    return Err(AgentError::SchemaValidation(format!(
                        "SessionStart hook blocked run: {reason}"
                    )));
                }
                HookDecision::Allow | HookDecision::ModifyInput { .. } => {}
            }
        }
        // Automatic hybrid bilingual memory recall injected ONLY as an ephemeral tail reminder
        // (0 KV prefix drift!). Context-aware on short/anaphoric turns, strictly token-budgeted,
        // filters out superseded memories, and blocks `Sensitive` memories on external cloud routes.
        if cfg.auto_recall_memory && !nola_store::conversation_access::blocked(&self.store,&session_id)?.contains("memory") {
            let recall_query = extract_context_aware_recall_query(user_prompt, &history);
            if !recall_query.is_empty() {
                let mem_token_budget = (budget.prompt_token_limit() / 25).clamp(256, 1_500);
                let exclude_sensitive = self.caller.discloses_externally(&cfg.route);
                let recalled = recall_scoped_memories(
                    &self.store,
                    &recall_query,
                    &run_ctx.workspace_root,
                    &session_id,
                    6,
                    mem_token_budget,
                    exclude_sensitive,
                );
                if !recalled.is_empty() {
                    let body = recalled
                        .iter()
                        .map(|m| format!("- [{}] {}: {}", m.namespace, m.title, m.content))
                        .collect::<Vec<_>>()
                        .join("\n");
                    pending_reminders.push(RuntimeReminder {
                        tag: "recalled_memory".into(),
                        text: format!("Relevant persisted memories:\n{body}"),
                    });
                }
            }
        }
        let mut total_usage = TokenUsage::default();
        let mut all_effects: Vec<ResourceEffect> = Vec::new();
        let mut final_text = String::new();
        let mut accumulated_text_segments: Vec<String> = Vec::new();
        let mut prior_step_trailing_newlines: Option<usize> = None;
        let mut steps = 0usize;
        let mut consecutive_output_limits = 0usize;
        let mut consecutive_empty_responses = 0usize;
        let mut cancelled = false;
        let mut stop_reason: Option<String> = None;
        // Real server-token calibration ratio (actual_input / estimated_input), clamped to [1.0, 2.5],
        // restored from persisted session state so multi-turn conversations stay calibrated!
        let mut token_calibration: f64 = persisted_token_calibration;
        // Optional execution deadline (e.g. NOLA_EXECUTION_DEADLINE_UNIX_MS from supervisor) for
        // one-shot ephemeral tail wrap-up reminders (0 KV prefix drift!).
        let execution_deadline_ms: Option<i64> = std::env::var("NOLA_EXECUTION_DEADLINE_UNIX_MS")
            .ok()
            .and_then(|s| s.trim().parse::<i64>().ok())
            .filter(|&v| v > 0);
        let mut deadline_warn_180_sent = false;
        let mut deadline_warn_60_sent = false;

        let mut active_route = cfg.route.clone();
        active_route.context_window = effective_context_window;
        // A process can exit while the provider is still preparing its first token.
        self.persist_state(
            &session_id,
            &state_key,
            &history,
            &active_policy,
            catalog.active_names(),
            &session_usage,
            token_calibration,
            learned_context_window,
            learned_context_window.map(|_| active_route.model.as_str()),
            &mut state_revision,
        )?;
        'turn: loop {
            if cfg.cancel.load(Ordering::Relaxed) {
                cancelled = true;
                break;
            }
            // Inject at most two one-shot ephemeral wrap-up reminders as execution deadline nears.
            if let Some(deadline_ms) = execution_deadline_ms {
                let remaining_secs = (deadline_ms.saturating_sub(now_ms())) / 1_000;
                if remaining_secs <= 60 && !deadline_warn_60_sent {
                    deadline_warn_60_sent = true;
                    deadline_warn_180_sent = true;
                    pending_reminders.push(RuntimeReminder {
                        tag: "time_budget_final".into(),
                        text: format!(
                            "Time budget warning: ~{}s remaining before hard timeout. Immediately write/save your best working deliverable(s), run a quick verification check, and conclude.",
                            remaining_secs.max(0)
                        ),
                    });
                } else if remaining_secs <= 180 && !deadline_warn_180_sent {
                    deadline_warn_180_sent = true;
                    pending_reminders.push(RuntimeReminder {
                        tag: "time_budget".into(),
                        text: format!(
                            "Time budget notice: ~{remaining_secs}s remaining. Stop broad exploration, converge on your solution, ensure all required output files are written to disk, and verify them."
                        ),
                    });
                }
            }
            // Drain any asynchronous messages delivered to this agent's inbox (e.g. from parent task_control).
            if let Some(inbox) = &cfg.inbox {
                if let Ok(mut q) = inbox.lock() {
                    for msg in q.drain(..) {
                        if !msg.trim().is_empty() {
                            history.push(HistoryMessage::User {
                                content: msg,
                                media: Vec::new(),
                            });
                        }
                    }
                }
            }
            if cfg.max_steps > 0 && steps >= cfg.max_steps {
                stop_reason = Some("max_steps".to_string());
                let _ = self.store.append_event(
                    &session_id,
                    "max_steps_reached",
                    json!({"session_id": session_id, "steps": steps, "max_steps": cfg.max_steps}),
                    DEFAULT_MAX_EVENTS_PER_SCOPE,
                );
                break;
            }
            steps += 1;

            // Prefix-stable tools & calibrated overhead estimation
            let tools = catalog.compile_preserving_prefix_order(&self.registry);
            let probe_req = StructuredModelRequest {
                frozen_system_prefix: cfg.frozen_system_blocks.clone(),
                prefix_stable_tools: tools.clone(),
                history: Vec::new(),
                ephemeral_tail_reminders: pending_reminders.clone(),
                max_output_tokens: budget.reserved_output_tokens,
                json_schema: cfg.json_schema.clone(),
            };
            let raw_overhead = estimate_request_tokens(&probe_req);
            // Scale overhead upward by calibration factor when provider tokenizer counts higher
            let mut calibrated_budget = ContextBudget {
                context_window_tokens: ((budget.context_window_tokens as f64) / token_calibration)
                    .round()
                    .max(MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS as f64) as usize,
                explicit_compact_threshold_tokens: budget.explicit_compact_threshold_tokens.map(
                    |t| ((t as f64) / token_calibration).round().max(1_024.0) as usize,
                ),
                ..budget
            };

            // Real LLM-assisted Tier-2 summarizer closure with automatic deterministic fallback
            // if the summarization call fails or returns empty content.
            let summarize_route = active_route.clone();
            let llm_summarizer = |slice: &[HistoryMessage], limit| -> Option<String> {
                summarize_history_with_caller(
                    self.caller.as_ref(),
                    &summarize_route,
                    slice,
                    limit,
                    Some(Arc::clone(&cfg.cancel)),
                )
            };

            // Pre-Compaction Memory Flush: harvest durable user preferences/constraints/decisions
            // from messages about to be folded so key directives persist into SQLite long-term memory.
            let flush_store = self.store.clone();
            let flush_ws_ns = workspace_memory_namespace(&run_ctx.workspace_root);
            let flush_sid = session_id.clone();
            let pre_compaction_flush = move |slice: &[HistoryMessage]| {
                if nola_store::conversation_access::blocked(&flush_store, &flush_sid)
                    .map(|g| g.contains("memory"))
                    .unwrap_or(false)
                {
                    return;
                }
                flush_durable_memories_before_fold(&flush_store, &flush_ws_ns, &flush_sid, slice);
            };

            // Three-tier compaction (Tier-1 stale-read/reasoning/micro -> Tier-2 LLM+WorkingState -> Tier-3 hard limit!)
            // Guarded by `CompactionLoopBreaker` (`consecutive_compactions >= 3` without >= 15% reduction
            // blocks further automatic compaction for this turn).
            if !compaction_breaker.is_blocked() {
                let trigger = calibrated_budget
                    .history_budget(raw_overhead, calibrated_budget.auto_compact_threshold());
                let pre_tokens = crate::compaction::estimate_history_tokens(&history);
                if pre_tokens > trigger {
                    let comp = compact_history_with_flush(
                        &mut history,
                        calibrated_budget,
                        raw_overhead,
                        &llm_summarizer,
                        Some(&pre_compaction_flush),
                        false,
                    );
                    compaction_breaker.record_attempt(comp.tokens_before, comp.tokens_after);
                    if comp.saved_tokens() > 0 {
                        self.emit_and_persist(
                            &session_id,
                            AgentEvent::Compacted {
                                tokens_before: comp.tokens_before,
                                tokens_after: comp.tokens_after,
                                micro_tools: comp.micro_compacted_tools,
                                summary_messages: comp.summary_compacted_messages,
                            },
                            &mut on_event,
                        );
                    }
                }
            }

            let step_reminders = std::mem::take(&mut pending_reminders);
            let mut request = StructuredModelRequest {
                frozen_system_prefix: cfg.frozen_system_blocks.clone(),
                prefix_stable_tools: tools.clone(),
                history: history.clone(),
                ephemeral_tail_reminders: step_reminders.clone(),
                max_output_tokens: budget.reserved_output_tokens,
                json_schema: cfg.json_schema.clone(),
            };
            // Compaction and approvals can take time. Read the effective parent/child
            // restrictions immediately before each outbound request, including retries.
            let store = self.store.clone();
            let owner = session_id.clone();
            let check_source = self.check_source;
            let registry = Arc::clone(&self.registry);
            let disclosure_caller = Arc::clone(&self.caller);
            let disclosure_route = cfg.route.clone();
            let restrict = Arc::new(move |request: &mut StructuredModelRequest| -> Result<(), StoreError> {
                // Frozen source text is an upper bound. Revocation may remove a
                // block, but this turn must not acquire newly enabled sources.
                let external = std::cell::OnceCell::new();
                for block in std::mem::take(&mut request.frozen_system_prefix) {
                    if let Some(source) = block.conversation_source_id() {
                        let Some(check) = check_source else { continue };
                        let route_is_external = external.get_or_init(|| disclosure_caller.discloses_externally(&disclosure_route));
                        if !check(&store, &owner, source, *route_is_external)? {
                            continue;
                        }
                    }
                    request.frozen_system_prefix.push(block);
                }
                let groups = nola_store::conversation_access::blocked(&store, &owner)?;
                if !groups.is_empty() {
                    request.prefix_stable_tools.retain(|schema| registry.get(&schema.name).is_some_and(|h| !nola_types::conversation_access::spec_blocked(&groups,&h.spec())));
                    if groups.contains("memory") {
                        request.ephemeral_tail_reminders.retain(|reminder| reminder.tag != "recalled_memory");
                    }
                }
                Ok(())
            });
            restrict(&mut request)?;
            let estimated_req_tokens = estimate_request_tokens(&request);

            let stream_reset_flag = Arc::new(AtomicBool::new(false));
            let physical_check = Arc::clone(&restrict);

            let mut step_streamed_text = false;
            let mut step_streamed_trailing_newlines = 0;
            let mut overflow_halvings: usize = 0;
            let mut retried_image_fallback = false;
            let mut retried_sampling_fallback = false;
            let resp = loop {
                let mut partial_text = String::new();
                let mut partial_reasoning = String::new();
                let mut last_checkpoint: Option<std::time::Instant> = None;
                let mut last_checkpoint_bytes: usize = 0;
                let mut checkpoint_error = None;
                let attempt_cancel = Arc::new(AtomicBool::new(cfg.cancel.load(Ordering::SeqCst)));
                let stream_reset_cb = Arc::clone(&stream_reset_flag);
                let attempt_physical_check = Arc::clone(&physical_check);
                let call_params = CallParams {
                    before_send: Some(Arc::new(move |request| {
                        attempt_physical_check(request)
                            .map_err(|error| LlmError::Wire(error.to_string()))
                    })),
                    generation: GenerationParams::default(),
                    fallbacks: Vec::new(),
                    cancel: Some(Arc::clone(&attempt_cancel)),
                    on_stream_reset: Some(Arc::new(move || {
                        stream_reset_cb.store(true, Ordering::SeqCst);
                    })),
                    on_retry: None,
                };
                let cancel_bridge_done = Arc::new((Mutex::new(false), Condvar::new()));
                let cancel_bridge_handle = {
                    let parent_cancel = Arc::clone(&cfg.cancel);
                    let child_cancel = Arc::clone(&attempt_cancel);
                    let done = Arc::clone(&cancel_bridge_done);
                    std::thread::spawn(move || {
                        let (lock, cvar) = &*done;
                        let mut finished = lock.lock().unwrap();
                        while !*finished {
                            if parent_cancel.load(Ordering::SeqCst) {
                                child_cancel.store(true, Ordering::SeqCst);
                                break;
                            }
                            let (guard, _) = cvar
                                .wait_timeout(finished, std::time::Duration::from_millis(25))
                                .unwrap();
                            finished = guard;
                        }
                    })
                };
                let mut checkpoint =
                    |history: &mut Vec<HistoryMessage>, text: &str, reasoning: &str| {
                        let has_partial = !text.is_empty() || !reasoning.is_empty();
                        if has_partial {
                            history.push(HistoryMessage::Assistant {
                                content: text.to_owned(),
                                reasoning: (!reasoning.is_empty()).then(|| reasoning.to_owned()),
                                tool_calls: Vec::new(),
                                continuation: None,
                            });
                        }
                        let result = self.persist_state(
                            &session_id,
                            &state_key,
                            history,
                            &active_policy,
                            catalog.active_names(),
                            &session_usage,
                            token_calibration,
                            learned_context_window,
                            learned_context_window.map(|_| active_route.model.as_str()),
                            &mut state_revision,
                        );
                        if has_partial {
                            history.pop();
                        }
                        result
                    };
                let response = self.caller.call_cancellable(
                    &active_route,
                    &request,
                    &call_params,
                    cfg.stream,
                    &mut |delta| {
                        if checkpoint_error.is_some() {
                            return;
                        }
                        if stream_reset_flag.swap(false, Ordering::SeqCst) {
                            partial_text.clear();
                            partial_reasoning.clear();
                            last_checkpoint_bytes = 0;
                            step_streamed_text = false;
                            step_streamed_trailing_newlines = 0;
                            if last_checkpoint.take().is_some() {
                                if let Err(err) = checkpoint(&mut history, "", "") {
                                    checkpoint_error = Some(err);
                                    attempt_cancel.store(true, Ordering::SeqCst);
                                    return;
                                }
                            }
                            on_event(AgentEvent::StreamReset);
                        }
                        match delta {
                            ModelStreamDelta::Text(t) if !t.is_empty() => {
                                partial_text.push_str(&t);
                                emit_step_text_delta(
                                    t,
                                    prior_step_trailing_newlines,
                                    &mut step_streamed_text,
                                    &mut step_streamed_trailing_newlines,
                                    &mut on_event,
                                );
                            }
                            ModelStreamDelta::Reasoning(r) if !r.is_empty() => {
                                partial_reasoning.push_str(&r);
                                on_event(AgentEvent::ReasoningDelta { delta: r });
                            }
                            _ => return,
                        }
                        // Bound writes during streaming. Save the first fragment for cold
                        // recovery, then scale the checkpoint interval mildly with history
                        // length (2s / 4s / 6s) and skip writes when no new bytes arrived.
                        let partial_bytes = partial_text.len() + partial_reasoning.len();
                        let checkpoint_interval_secs = match history.len() {
                            0..=40 => 2,
                            41..=120 => 4,
                            _ => 6,
                        };
                        if checkpoint_error.is_none()
                            && partial_bytes > last_checkpoint_bytes
                            && last_checkpoint
                                .is_none_or(|at| at.elapsed().as_secs() >= checkpoint_interval_secs)
                        {
                            if let Err(err) =
                                checkpoint(&mut history, &partial_text, &partial_reasoning)
                            {
                                checkpoint_error = Some(err);
                                attempt_cancel.store(true, Ordering::SeqCst);
                            }
                            last_checkpoint = Some(std::time::Instant::now());
                            last_checkpoint_bytes = partial_bytes;
                        }
                    },
                );
                {
                    let (lock, cvar) = &*cancel_bridge_done;
                    *lock.lock().unwrap() = true;
                    cvar.notify_all();
                }
                let _ = cancel_bridge_handle.join();
                if let Some(error) = checkpoint_error {
                    return Err(error);
                }
                if stream_reset_flag.swap(false, Ordering::SeqCst) {
                    partial_text.clear();
                    partial_reasoning.clear();
                    step_streamed_text = false;
                    step_streamed_trailing_newlines = 0;
                    if last_checkpoint.is_some() {
                        checkpoint(&mut history, "", "")?;
                    }
                    on_event(AgentEvent::StreamReset);
                }
                match response {
                    Ok(response) => break response,
                    Err(error)
                        if overflow_halvings < MAX_DYNAMIC_OVERFLOW_HALVINGS
                            && is_context_overflow_error(&error) =>
                    {
                        drop(checkpoint);
                        let prev_max_output = request.max_output_tokens;
                        let mut total_tokens_before: Option<usize> = None;
                        let mut last_tokens_after: usize = 0;
                        let mut total_micro_tools: usize = 0;
                        let mut total_summary_messages: usize = 0;
                        let mut made_progress = false;
                        let mut overflow_error_hint: Option<&str> = match &error {
                            LlmError::Status { body, .. } => Some(body.as_str()),
                            LlmError::Wire(msg) => Some(msg.as_str()),
                            _ => None,
                        };

                        while overflow_halvings < MAX_DYNAMIC_OVERFLOW_HALVINGS {
                            let prev_window = effective_context_window;
                            effective_context_window = match overflow_error_hint.take() {
                                Some(hint) => next_context_window_on_overflow(prev_window, Some(hint)),
                                None => halve_context_window_on_overflow(prev_window),
                            };
                            overflow_halvings += 1;
                            learned_context_window = Some(effective_context_window);
                            active_route.context_window = effective_context_window;
                            budget = ContextBudget::for_window(
                                effective_context_window,
                                active_route.capabilities.reasoning,
                            )
                            .with_explicit_output_limit(active_route.max_output_tokens)
                            .with_explicit_compact_threshold(active_route.compact_threshold_tokens);
                            calibrated_budget = ContextBudget {
                                context_window_tokens: ((budget.context_window_tokens as f64)
                                    / token_calibration)
                                    .round()
                                    .max(MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS as f64)
                                    as usize,
                                explicit_compact_threshold_tokens: budget
                                    .explicit_compact_threshold_tokens
                                    .map(|t| {
                                        ((t as f64) / token_calibration).round().max(1_024.0)
                                            as usize
                                    }),
                                ..budget
                            };

                            let overflow_summarizer =
                                |slice: &[HistoryMessage], limit| -> Option<String> {
                                    summarize_history_with_caller(
                                        self.caller.as_ref(),
                                        &active_route,
                                        slice,
                                        limit,
                                        Some(Arc::clone(&cfg.cancel)),
                                    )
                                };
                            let forced = compact_history_with_flush(
                                &mut history,
                                calibrated_budget,
                                raw_overhead,
                                &overflow_summarizer,
                                Some(&pre_compaction_flush),
                                true,
                            );
                            total_tokens_before.get_or_insert(forced.tokens_before);
                            last_tokens_after = forced.tokens_after;
                            total_micro_tools =
                                total_micro_tools.saturating_add(forced.micro_compacted_tools);
                            total_summary_messages = total_summary_messages
                                .saturating_add(forced.summary_compacted_messages);

                            let output_shrank = budget.reserved_output_tokens < prev_max_output;
                            if forced.saved_tokens() > 0 || output_shrank {
                                made_progress = true;
                                break;
                            }
                            if effective_context_window == prev_window {
                                break;
                            }
                        }

                        if !made_progress {
                            let has_partial =
                                !partial_text.is_empty() || !partial_reasoning.is_empty();
                            if has_partial {
                                history.push(HistoryMessage::Assistant {
                                    content: partial_text.clone(),
                                    reasoning: (!partial_reasoning.is_empty())
                                        .then(|| partial_reasoning.clone()),
                                    tool_calls: Vec::new(),
                                    continuation: None,
                                });
                            }
                            let persist_res = self.persist_state(
                                &session_id,
                                &state_key,
                                &history,
                                &active_policy,
                                catalog.active_names(),
                                &session_usage,
                                token_calibration,
                                learned_context_window,
                                learned_context_window.map(|_| active_route.model.as_str()),
                                &mut state_revision,
                            );
                            if has_partial {
                                history.pop();
                            }
                            persist_res?;
                            return Err(AgentError::Llm(error));
                        }
                        if last_checkpoint.is_some() {
                            on_event(AgentEvent::StreamReset);
                        }
                        if let Some(before) = total_tokens_before {
                            if before > last_tokens_after {
                                self.emit_and_persist(
                                    &session_id,
                                    AgentEvent::Compacted {
                                        tokens_before: before,
                                        tokens_after: last_tokens_after,
                                        micro_tools: total_micro_tools,
                                        summary_messages: total_summary_messages,
                                    },
                                    &mut on_event,
                                );
                            }
                        }
                        token_calibration = (token_calibration * 1.25).clamp(1.0, 2.5);
                        self.persist_state(
                            &session_id,
                            &state_key,
                            &history,
                            &active_policy,
                            catalog.active_names(),
                            &session_usage,
                            token_calibration,
                            learned_context_window,
                            learned_context_window.map(|_| active_route.model.as_str()),
                            &mut state_revision,
                        )?;
                        request.history = history.clone();
                        request.max_output_tokens = budget.reserved_output_tokens;
                        restrict(&mut request)?;
                        step_streamed_text = false;
                        step_streamed_trailing_newlines = 0;
                    }
                    Err(error)
                        if !retried_image_fallback
                            && active_route.capabilities.image_input
                            && request_has_image_media(&request)
                            && nola_llm::is_image_input_unsupported_error(&error) =>
                    {
                        active_route.capabilities.image_input = false;
                        sanitize_history_media_for_route(&mut history, &active_route);
                        if last_checkpoint.is_some() {
                            on_event(AgentEvent::StreamReset);
                        }
                        checkpoint(&mut history, "", "")?;
                        request.history = history.clone();
                        restrict(&mut request)?;
                        step_streamed_text = false;
                        step_streamed_trailing_newlines = 0;
                        retried_image_fallback = true;
                    }
                    Err(error)
                        if !retried_sampling_fallback
                            && active_route.capabilities.sampling_parameters
                            && (active_route.temperature.is_some()
                                || active_route.top_p.is_some()
                                || active_route.top_k.is_some())
                            && nola_llm::is_sampling_parameter_unsupported_error(&error) =>
                    {
                        active_route.capabilities.sampling_parameters = false;
                        active_route.temperature = None;
                        active_route.top_p = None;
                        active_route.top_k = None;
                        if last_checkpoint.is_some() {
                            on_event(AgentEvent::StreamReset);
                        }
                        step_streamed_text = false;
                        step_streamed_trailing_newlines = 0;
                        retried_sampling_fallback = true;
                    }
                    Err(error) => {
                        checkpoint(&mut history, &partial_text, &partial_reasoning)?;
                        if matches!(error, LlmError::Cancelled) {
                            if !partial_text.is_empty() {
                                accumulated_text_segments.push(partial_text);
                            }
                            cancelled = true;
                            break 'turn;
                        }
                        return Err(AgentError::Llm(error));
                    }
                }
            };

            // Preserve assistant text emitted before or after tool calls across multi-step turns!
            if !resp.content.trim().is_empty() {
                if cfg.stream && !step_streamed_text {
                    emit_step_text_delta(
                        resp.content.clone(),
                        prior_step_trailing_newlines,
                        &mut step_streamed_text,
                        &mut step_streamed_trailing_newlines,
                        &mut on_event,
                    );
                }
                accumulated_text_segments.push(resp.content.clone());
                prior_step_trailing_newlines =
                    Some(resp.content.chars().rev().take_while(|&c| c == '\n').count());
            } else if step_streamed_text {
                prior_step_trailing_newlines = Some(step_streamed_trailing_newlines);
            }

            // Calibrate local estimator using real server-reported input tokens.
            // Anthropic reports `input_tokens` excluding cached prompt tokens, so include
            // `cache_read_tokens` and `cache_write_tokens` for total prompt size.
            let reported_input_tokens = if cfg.route.protocol == ModelProtocol::AnthropicMessages {
                resp.usage
                    .input_tokens
                    .saturating_add(resp.usage.cache_read_tokens)
                    .saturating_add(resp.usage.cache_write_tokens)
            } else {
                resp.usage.input_tokens
            };
            if reported_input_tokens > 0 && estimated_req_tokens > 0 {
                let ratio = (reported_input_tokens as f64) / (estimated_req_tokens as f64);
                let clamped = ratio.clamp(1.0, 2.5);
                token_calibration = (token_calibration * 0.6 + clamped * 0.4).clamp(1.0, 2.5);
            }

            let mut step_usage = resp.usage.clone();
            if step_usage.reasoning_tokens == 0 {
                if let Some(ref r) = resp.reasoning {
                    if !r.trim().is_empty() {
                        let est = nola_types::estimate_text_tokens(r) as u64;
                        step_usage.reasoning_tokens = if step_usage.output_tokens > 0 {
                            est.min(step_usage.output_tokens)
                        } else {
                            est
                        };
                    }
                }
            }
            accumulate_usage(&mut total_usage, &step_usage);
            accumulate_usage(&mut session_usage, &step_usage);

            // Record assistant turn verbatim (merging into a trailing Assistant message on
            // OutputLimit/empty retries so we never leave consecutive Assistant entries).
            push_or_merge_assistant_history(
                &mut history,
                resp.content.clone(),
                resp.reasoning.clone(),
                resp.tool_calls.clone(),
                resp.continuation.clone(),
            );

            // Handle OutputLimit cleanly (truncated tool calls were already atomically discarded!)
            if resp.stop_reason == ModelStopReason::OutputLimit {
                consecutive_output_limits += 1;
                if consecutive_output_limits >= MAX_CONSECUTIVE_OUTPUT_LIMITS {
                    final_text = if cfg.json_schema.is_some() {
                        resp.content
                    } else {
                        join_assistant_segments(&accumulated_text_segments)
                    };
                    self.persist_state(
                        &session_id,
                        &state_key,
                        &history,
                        &active_policy,
                        catalog.active_names(),
                        &session_usage,
                        token_calibration,
                        learned_context_window,
                        learned_context_window.map(|_| active_route.model.as_str()),
                        &mut state_revision,
                    )?;
                    break;
                }
                pending_reminders.push(RuntimeReminder {
                    tag: "output_limit".into(),
                    text: "Your previous response reached max_output_tokens and was truncated. Any partial tool call was safely discarded. Continue cleanly using smaller, focused edits.".into(),
                });
                self.persist_state(
                    &session_id,
                    &state_key,
                    &history,
                    &active_policy,
                    catalog.active_names(),
                    &session_usage,
                    token_calibration,
                    learned_context_window,
                    learned_context_window.map(|_| active_route.model.as_str()),
                    &mut state_revision,
                )?;
                continue;
            }
            consecutive_output_limits = 0;

            // Final assistant response (no tool calls)
            if resp.tool_calls.is_empty() {
                // Guard against reasoning-only empty turns (e.g. model streamed thousands of
                // reasoning tokens then stopped with empty content & no tool calls): nudge to continue!
                if resp.content.trim().is_empty() {
                    consecutive_empty_responses += 1;
                    if consecutive_empty_responses <= MAX_CONSECUTIVE_EMPTY_RESPONSES {
                        if matches!(
                            history.last(),
                            Some(HistoryMessage::Assistant {
                                content,
                                tool_calls,
                                ..
                            }) if content.trim().is_empty() && tool_calls.is_empty()
                        ) {
                            history.pop();
                        }
                        pending_reminders.push(RuntimeReminder {
                            tag: "empty_response".into(),
                            text: "Your previous turn produced only internal reasoning with empty visible output and no tool calls. Continue directly by invoking the next tool call or providing your final answer.".into(),
                        });
                        self.persist_state(
                            &session_id,
                            &state_key,
                            &history,
                            &active_policy,
                            catalog.active_names(),
                            &session_usage,
                            token_calibration,
                            learned_context_window,
                            learned_context_window.map(|_| active_route.model.as_str()),
                            &mut state_revision,
                        )?;
                        continue;
                    }
                }
                if let Some(schema) = &cfg.json_schema {
                    validate_json_output(&resp.content, schema)?;
                }
                final_text = if cfg.json_schema.is_some() {
                    resp.content
                } else {
                    join_assistant_segments(&accumulated_text_segments)
                };
                self.persist_state(
                    &session_id,
                    &state_key,
                    &history,
                    &active_policy,
                    catalog.active_names(),
                    &session_usage,
                    token_calibration,
                    learned_context_window,
                    learned_context_window.map(|_| active_route.model.as_str()),
                    &mut state_revision,
                )?;
                break;
            }
            consecutive_empty_responses = 0;

            for tc in &resp.tool_calls {
                self.emit_and_persist(
                    &session_id,
                    AgentEvent::ToolStarted {
                        call_id: tc.call_id.clone(),
                        name: tc.name.clone(),
                        arguments: tc.arguments.clone(),
                    },
                    &mut on_event,
                );
            }

            // Skill batch hygiene: `skill_load` MUST be invoked alone first before calling other
            // tools so the model actually reads the skill instructions before acting.
            let has_skill_load = resp.tool_calls.iter().any(|tc| tc.name == "skill_load");
            let has_non_skill_load = resp.tool_calls.iter().any(|tc| tc.name != "skill_load");
            let mixed_skill_batch = has_skill_load && has_non_skill_load;

            // Execute tool batch: read-only batches (including read-only git actions) run in parallel!
            let all_read_only = !mixed_skill_batch
                && resp.tool_calls.len() > 1
                && resp.tool_calls.iter().all(|tc| {
                    if tc.name == "set_workspace" {
                        return false;
                    }
                    if tc.name == "git" {
                        return matches!(
                            tc.arguments.get("action").and_then(|v| v.as_str()).unwrap_or(""),
                            "status" | "diff" | "log" | "show" | "blame" | "worktree_list"
                        );
                    }
                    self.registry
                        .get(&tc.name)
                        .map(|h| h.spec().read_only)
                        .unwrap_or(false)
                });

            let outcomes: Vec<MiddlewareOutcome> = if mixed_skill_batch {
                resp.tool_calls
                    .iter()
                    .map(|_| MiddlewareOutcome {
                        result: ToolExecutionResult::err_structured(
                            "mixed_skill_load_batch",
                            "skill_load cannot be mixed with other tools in the same batch; invoke skill_load alone first so you can read and follow its instructions before running other tools.",
                            None,
                        ),
                        reminders: Vec::new(),
                    })
                    .collect()
            } else if all_read_only {
                let mut collected = Vec::with_capacity(resp.tool_calls.len());
                for chunk in resp.tool_calls.chunks(MAX_PARALLEL_READ_TOOLS) {
                    if cfg.cancel.load(Ordering::Relaxed)
                    {
                        cancelled = true;
                        for _ in chunk {
                            collected.push(MiddlewareOutcome {
                                result: ToolExecutionResult::err_structured(
                                    "cancelled",
                                    "execution cancelled",
                                    None,
                                ),
                                reminders: Vec::new(),
                            });
                        }
                        continue;
                    }
                    let mw = &middleware;
                    let run_ctx_ref = &run_ctx;
                    let chunk_out: Vec<_> = std::thread::scope(|s| {
                        let handles: Vec<_> = chunk
                            .iter()
                            .map(|tc| {
                                let name = tc.name.as_str();
                                let args = tc.arguments.clone();
                                s.spawn(move || mw.execute(&self.registry, run_ctx_ref, name, args))
                            })
                            .collect();
                        handles
                            .into_iter()
                            .map(|h| {
                                h.join().unwrap_or_else(|_| MiddlewareOutcome {
                                    result: ToolExecutionResult::err_structured(
                                        "tool_panic",
                                        "parallel read-only tool thread panicked",
                                        None,
                                    ),
                                    reminders: Vec::new(),
                                })
                            })
                            .collect()
                    });
                    collected.extend(chunk_out);
                }
                collected
            } else {
                let mut collected = Vec::with_capacity(resp.tool_calls.len());
                for tc in &resp.tool_calls {
                    if cfg.cancel.load(Ordering::Relaxed)
                    {
                        cancelled = true;
                        collected.push(MiddlewareOutcome {
                            result: ToolExecutionResult::err_structured(
                                "cancelled",
                                "execution cancelled",
                                None,
                            ),
                            reminders: Vec::new(),
                        });
                        continue;
                    }
                    let outcome = middleware.execute(
                        &self.registry,
                        &run_ctx,
                        &tc.name,
                        tc.arguments.clone(),
                    );
                    if tc.name == "set_workspace" && !outcome.result.is_error {
                        let val = outcome.result.payload.to_model_value();
                        if let Some(new_ws) = val.get("workspace_root").and_then(|v| v.as_str()) {
                            let new_path = std::path::PathBuf::from(new_ws);
                            if new_path.is_dir() {
                                run_ctx.workspace_root = new_path.clone();
                                if let Ok(mut ws) = live_workspace.write() {
                                    *ws = new_path;
                                }
                                active_policy.apply_durable_grants(
                                    &self.store,
                                    &session_id,
                                    &run_ctx.workspace_root,
                                );
                                middleware.update_policy(active_policy.clone());
                            }
                        }
                    }
                    collected.push(outcome);
                }
                collected
            };

            let mut guard_batch = Vec::with_capacity(resp.tool_calls.len());
            for (tc, out) in resp.tool_calls.iter().zip(outcomes) {
                // Auto-activate ONLY explicitly requested deferred tools returned by `tool_search`
                // strictly at tail (never blindly activating all 40 tools on an empty browse query!).
                if tc.name == "tool_search" && !out.result.is_error {
                    let val = out.result.payload.to_model_value();
                    if let Some(arr) = val.get("activate_names").and_then(|v| v.as_array()) {
                        let names: Vec<String> = arr
                            .iter()
                            .filter_map(|v| v.as_str())
                            .take(8)
                            .map(ToString::to_string)
                            .collect();
                        catalog.activate_tail(&names, &self.registry);
                    }
                }
                // Reference loaded skill concisely as an ephemeral tail reminder without duplicating
                // the full skill body (which is already present in the tool result above!).
                if tc.name == "skill_load" && !out.result.is_error {
                    let val = out.result.payload.to_model_value();
                    if val.get("body").and_then(|v| v.as_str()).is_some() {
                        let skill_name = val
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("skill");
                        pending_reminders.push(RuntimeReminder {
                            tag: format!("skill:{skill_name}"),
                            text: format!(
                                "Follow the loaded '{skill_name}' skill instructions from the tool result above."
                            ),
                        });
                    }
                }
                // Live workspace switch: immediately update `run_ctx.workspace_root`, refresh
                // workspace-scoped durable grants, and persist onto the SQLite `Session` row so
                // subsequent tools in this turn (and reloads across all clients) use the new root.
                if tc.name == "set_workspace" && !out.result.is_error {
                    let val = out.result.payload.to_model_value();
                    if let Some(new_ws) = val.get("workspace_root").and_then(|v| v.as_str()) {
                        let new_path = std::path::PathBuf::from(new_ws);
                        if new_path.is_dir() {
                            if run_ctx.workspace_root != new_path {
                                run_ctx.workspace_root = new_path.clone();
                                if let Ok(mut ws) = live_workspace.write() {
                                    *ws = new_path;
                                }
                                active_policy.apply_durable_grants(
                                    &self.store,
                                    &session_id,
                                    &run_ctx.workspace_root,
                                );
                                middleware.update_policy(active_policy.clone());
                            }
                            if let Ok(Some(mut sess)) = self.store.get_session(&session_id) {
                                sess.workspace_root = new_ws.to_string();
                                sess.updated_at_ms = now_ms();
                                let _ = self.store.upsert_session(&sess);
                            }
                            pending_reminders.push(RuntimeReminder {
                                tag: "workspace_switched".into(),
                                text: format!(
                                    "Active conversation workspace is now {new_ws}. Subsequent file, git, and bash tools now operate inside this workspace."
                                ),
                            });
                        }
                    }
                }

                pending_reminders.extend(out.reminders);
                all_effects.extend(out.result.effects.clone());
                verification_tracker.record_tool_outcome(
                    steps,
                    &tc.name,
                    &tc.arguments,
                    &out.result,
                );
                // Auto-spill oversized tool payloads (>24 KiB) to disk OutputStore
                // so huge logs/diffs never blow up the LLM context window, and auto-activate
                // `tool_output` at the catalog tail so the model can immediately inspect slices!
                let mut full_output_ref: Option<String> = None;
                let effective_payload = if tc.name != "tool_output" {
                    if let Some((compact, meta)) = run_ctx.output_store.maybe_spill_payload_scoped(
                        &session_id,
                        &tc.name,
                        &out.result.payload,
                        nola_tools::DEFAULT_SPILL_THRESHOLD_BYTES,
                    ) {
                        full_output_ref = Some(meta.path.display().to_string());
                        catalog.activate_tail(&["tool_output".to_string()], &self.registry);
                        compact
                    } else {
                        out.result.payload.clone()
                    }
                } else {
                    out.result.payload.clone()
                };
                let (accepted_media, omitted_notes) =
                    filter_media_for_route(&out.result.media, &active_route);
                let effective_payload = if omitted_notes.is_empty() {
                    effective_payload
                } else {
                    attach_media_omission_notes(effective_payload, &omitted_notes)
                };
                self.emit_and_persist(
                    &session_id,
                    AgentEvent::ToolFinished {
                        call_id: tc.call_id.clone(),
                        name: tc.name.clone(),
                        is_error: out.result.is_error,
                        summary: effective_payload.ui_summary().to_string(),
                        effects: out.result.effects.clone(),
                        full_output_ref,
                    },
                    &mut on_event,
                );
                history.push(HistoryMessage::Tool {
                    call_id: tc.call_id.clone(),
                    tool_name: tc.name.clone(),
                    payload: effective_payload,
                    is_error: out.result.is_error,
                    media: accepted_media,
                });
                guard_batch.push((tc.name.clone(), tc.arguments.clone(), out.result));
            }

            // Drain any nested effects/reminders emitted by QuickJS `code_exec` host tool calls
            if let Ok(mut effs) = nested_effects.lock() {
                if !effs.is_empty() {
                    let drained: Vec<ResourceEffect> = effs.drain(..).collect();
                    verification_tracker.record_effects(steps, &drained);
                    all_effects.extend(drained);
                }
            }
            if let Ok(mut rems) = nested_reminders.lock() {
                pending_reminders.extend(rems.drain(..));
            }

            // Cap active tool media attachments in history (keeping the newest 3) so long
            // vision sessions do not re-prefill dozens of stale base64 images every turn.
            evict_stale_tool_media(&mut history, MAX_ACTIVE_TOOL_MEDIA_ATTACHMENTS);

            match loop_guard.observe_batch_verdict(&guard_batch) {
                LoopGuardVerdict::Continue => {}
                LoopGuardVerdict::Remind(reminder) => {
                    pending_reminders.push(reminder);
                }
                LoopGuardVerdict::TerminateNoProgress(summary) => {
                    stop_reason = Some("no_progress".into());
                    if cfg.stream {
                        emit_step_text_delta(
                            summary.clone(),
                            prior_step_trailing_newlines,
                            &mut step_streamed_text,
                            &mut step_streamed_trailing_newlines,
                            &mut on_event,
                        );
                    }
                    accumulated_text_segments.push(summary.clone());
                    final_text = join_assistant_segments(&accumulated_text_segments);
                    history.push(HistoryMessage::Assistant {
                        content: summary,
                        reasoning: None,
                        tool_calls: Vec::new(),
                        continuation: None,
                    });
                    self.persist_state(
                        &session_id,
                        &state_key,
                        &history,
                        &active_policy,
                        catalog.active_names(),
                        &session_usage,
                        token_calibration,
                        learned_context_window,
                        learned_context_window.map(|_| active_route.model.as_str()),
                        &mut state_revision,
                    )?;
                    break;
                }
            }

            self.persist_state(
                &session_id,
                &state_key,
                &history,
                &active_policy,
                catalog.active_names(),
                &session_usage,
                token_calibration,
                learned_context_window,
                learned_context_window.map(|_| active_route.model.as_str()),
                &mut state_revision,
            )?;
        }

        if final_text.is_empty() && !accumulated_text_segments.is_empty() {
            final_text = join_assistant_segments(&accumulated_text_segments);
        }

        let verification_summary = verification_tracker.finalize();
        if let Some(ref summary) = verification_summary {
            if let Ok(val) = serde_json::to_value(summary) {
                let _ = self
                    .store
                    .set_kv(&format!("turn_verification:{session_id}"), &val);
                let _ = self.store.append_event(
                    &session_id,
                    "verification_summary",
                    val,
                    DEFAULT_MAX_EVENTS_PER_SCOPE,
                );
            }
        }

        let stop_payload = json!({
            "session_id": session_id,
            "steps": steps,
            "cancelled": cancelled,
            "stop_reason": stop_reason,
            "final_text_len": final_text.len(),
            "verification": verification_summary,
        });
        let _ = middleware
            .hooks
            .run_event(HookEvent::Stop, "session", &stop_payload);

        self.emit_and_persist(
            &session_id,
            AgentEvent::TurnCompleted {
                session_id: session_id.clone(),
                steps,
                usage: total_usage.clone(),
                final_text: final_text.clone(),
                stop_reason: stop_reason.clone(),
            },
            &mut on_event,
        );

        Ok(AgentRunResult {
            session_id,
            final_text,
            steps,
            usage: total_usage,
            effects: all_effects,
            cancelled,
            stop_reason,
            verification: verification_summary,
        })
    }

    pub fn load_session_events(&self, session_id: &str, after_seq: i64) -> Result<EventPage, StoreError> {
        self.store.events_after(session_id, after_seq, 500)
    }

    #[allow(clippy::too_many_arguments)]
    fn persist_state(
        &self,
        session_id: &str,
        key: &str,
        history: &[HistoryMessage],
        policy: &EffectivePolicy,
        activated_tools: &[String],
        usage: &TokenUsage,
        token_calibration: f64,
        effective_context_window: Option<usize>,
        effective_context_model: Option<&str>,
        expected_revision: &mut u64,
    ) -> Result<(), AgentError> {
        let next_revision = expected_revision.saturating_add(1);
        let val = serde_json::to_value(PersistedSessionStateRef {
            history,
            policy,
            activated_tools,
            usage,
            revision: next_revision,
            token_calibration: token_calibration.clamp(1.0, 2.5),
            effective_context_window,
            effective_context_model,
        })
        .unwrap_or(json!({}));
        let committed =
            self.store
                .set_kv_cas_json_revision(key, &val, Some(*expected_revision))?;
        if !committed {
            return Err(AgentError::ConcurrentSessionConflict {
                session_id: session_id.to_string(),
                reason: format!(
                    "stored state at '{key}' advanced past expected revision {expected_revision}"
                ),
            });
        }
        *expected_revision = next_revision;
        Ok(())
    }

    fn emit_and_persist(
        &self,
        session_id: &str,
        event: AgentEvent,
        on_event: &mut impl FnMut(AgentEvent),
    ) {
        if let Ok(val) = serde_json::to_value(&event) {
            let kind = val
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or("event")
                .to_string();
            let _ = self
                .store
                .append_event(session_id, &kind, val, DEFAULT_MAX_EVENTS_PER_SCOPE);
        }
        on_event(event);
    }
}

fn poll_store_cancel_flag(
    store: &Store,
    key: &str,
    cancel: &AtomicBool,
    started_at: i64,
    run_id: Option<&str>,
) -> bool {
    let Some(value) = store.get_kv(key).ok().flatten() else {
        return false;
    };
    let requested = match &value {
        Value::Bool(true) => true,
        Value::String(s) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes"
        ),
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::Object(record) => {
            let timestamp = record.get("requested_at_ms").and_then(Value::as_i64);
            record
                .get("cancel_requested")
                .and_then(Value::as_bool)
                .unwrap_or(timestamp.is_some())
                && timestamp.is_none_or(|ts| ts >= started_at)
                && record
                    .get("run_id")
                    .and_then(Value::as_str)
                    .is_none_or(|target| Some(target) == run_id)
        }
        _ => false,
    };
    if requested {
        cancel.store(true, Ordering::SeqCst);
        let _ = store.delete_kv_if_unchanged(key, &value);
        true
    } else {
        false
    }
}

fn filter_media_for_route(
    media: &[MediaAttachment],
    route: &ModelRouteConfig,
) -> (Vec<MediaAttachment>, Vec<String>) {
    if media.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let limits = adapter_for(route.protocol).media_limits();
    let mut accepted = Vec::new();
    let mut notes = Vec::new();
    for att in media {
        let mime = att.mime_type.trim().to_ascii_lowercase();
        let is_image = matches!(
            mime.as_str(),
            "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
        );
        let is_pdf = mime == "application/pdf";
        let is_audio = nola_llm::is_supported_audio_mime(&mime);
        if !is_image && !is_pdf && !is_audio {
            notes.push(format!(
                "Omitted media '{}' ({}): unsupported mime type",
                att.filename, att.mime_type
            ));
            continue;
        }
        if is_audio && !limits.supports_audio {
            notes.push(format!(
                "Omitted audio '{}' ({}): protocol {:?} does not support audio input",
                att.filename, att.mime_type, route.protocol
            ));
            continue;
        }
        if is_image && !route.capabilities.image_input {
            notes.push(format!(
                "Omitted image '{}' ({} bytes): active model '{}' does not support image_input",
                att.filename, att.raw_bytes_len, route.model
            ));
            continue;
        }
        if is_pdf && !route.capabilities.native_pdf_input {
            notes.push(format!(
                "Omitted PDF '{}' ({} bytes): active model '{}' does not support native_pdf_input",
                att.filename, att.raw_bytes_len, route.model
            ));
            continue;
        }
        if att.raw_bytes_len > limits.max_bytes_per_item {
            notes.push(format!(
                "Omitted media '{}' ({} bytes): exceeds {:?} protocol limit ({} bytes)",
                att.filename, att.raw_bytes_len, route.protocol, limits.max_bytes_per_item
            ));
            continue;
        }
        if accepted.len() >= limits.max_items_per_request {
            notes.push(format!(
                "Omitted media '{}': exceeds protocol attachment count cap ({})",
                att.filename, limits.max_items_per_request
            ));
            continue;
        }
        accepted.push(att.clone());
    }
    (accepted, notes)
}

fn attach_media_omission_notes(payload: ToolModelPayload, notes: &[String]) -> ToolModelPayload {
    if notes.is_empty() {
        return payload;
    }
    let summary = payload.ui_summary().to_string();
    match payload {
        ToolModelPayload::Structured { mut model_data, .. } => {
            if let Some(obj) = model_data.as_object_mut() {
                obj.insert("media_omitted".into(), json!(notes));
            } else {
                model_data = json!({ "result": model_data, "media_omitted": notes });
            }
            ToolModelPayload::structured(model_data, summary)
        }
        ToolModelPayload::Text(mut text) => {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format!("[Media omitted: {}]", notes.join("; ")));
            ToolModelPayload::Text(text)
        }
    }
}

fn sanitize_history_media_for_route(history: &mut [HistoryMessage], route: &ModelRouteConfig) {
    for msg in history.iter_mut() {
        match msg {
            HistoryMessage::Tool { payload, media, .. } => {
                if !media.is_empty() {
                    let (accepted, notes) = filter_media_for_route(media, route);
                    if !notes.is_empty() {
                        *media = accepted;
                        let current = std::mem::replace(payload, ToolModelPayload::text(""));
                        *payload = attach_media_omission_notes(current, &notes);
                    }
                }
            }
            HistoryMessage::User { content, media } => {
                if !media.is_empty() {
                    let (accepted, notes) = filter_media_for_route(media, route);
                    if !notes.is_empty() {
                        *media = accepted;
                        if !content.is_empty() {
                            content.push('\n');
                        }
                        content.push_str(&format!("[Media omitted: {}]", notes.join("; ")));
                    }
                }
            }
            HistoryMessage::Assistant { .. } => {}
        }
    }
}

pub(crate) fn evict_stale_tool_media(history: &mut [HistoryMessage], max_active: usize) {
    let total_media: usize = history
        .iter()
        .map(|m| match m {
            HistoryMessage::Tool { media, .. } => media.len(),
            _ => 0,
        })
        .sum();
    if total_media <= max_active {
        return;
    }
    let mut to_drop = total_media - max_active;
    for msg in history.iter_mut() {
        if to_drop == 0 {
            break;
        }
        if let HistoryMessage::Tool { media, .. } = msg {
            if !media.is_empty() {
                if media.len() <= to_drop {
                    to_drop -= media.len();
                    media.clear();
                } else {
                    media.drain(..to_drop);
                    to_drop = 0;
                }
            }
        }
    }
}

fn request_has_image_media(req: &StructuredModelRequest) -> bool {
    req.history.iter().any(|msg| {
        let media = match msg {
            HistoryMessage::User { media, .. } | HistoryMessage::Tool { media, .. } => {
                media.as_slice()
            }
            HistoryMessage::Assistant { .. } => &[],
        };
        media.iter().any(|att| {
            matches!(
                att.mime_type.trim().to_ascii_lowercase().as_str(),
                "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp"
            )
        })
    })
}

fn is_context_overflow_error(err: &LlmError) -> bool {
    let body = match err {
        LlmError::Status {
            status: 400 | 413,
            body,
        } => body.as_str(),
        LlmError::Wire(msg) => msg.as_str(),
        _ => return false,
    };
    is_context_overflow_message(body)
}

/// Build a context-aware bilingual recall query.
/// When the current prompt is short/anaphoric (e.g. `"继续"` / `"ok go ahead"`), blends in
/// the immediately preceding user turn so auto-recall stays on-topic.
fn extract_context_aware_recall_query(prompt: &str, history: &[HistoryMessage]) -> String {
    let mut combined = prompt.trim().to_string();
    let (asc, cjk) = extract_bilingual_terms(&combined);
    if asc.len() + cjk.len() < 2 {
        // Look back past the newly-appended current user message for the previous user turn.
        let prior_user = history
            .iter()
            .rev()
            .skip(1)
            .find_map(|m| match m {
                HistoryMessage::User { content, .. }
                    if !content.trim_start().starts_with("<compacted_history_summary>")
                        && !content.trim().is_empty() =>
                {
                    Some(content.as_str())
                }
                _ => None,
            });
        if let Some(prev) = prior_user {
            if !combined.is_empty() {
                combined.push(' ');
            }
            combined.extend(prev.chars().take(240));
        }
    }
    let (ascii_terms, cjk_terms) = extract_bilingual_terms(&combined);
    if ascii_terms.is_empty() && cjk_terms.is_empty() {
        return String::new();
    }
    // Preserve raw trimmed query when compact so exact phrase bonus works alongside bilingual terms.
    if combined.chars().count() <= 160 {
        return combined;
    }
    ascii_terms
        .into_iter()
        .chain(cjk_terms)
        .take(24)
        .collect::<Vec<_>>()
        .join(" ")
}

fn accumulate_usage(dst: &mut TokenUsage, src: &TokenUsage) {
    dst.input_tokens = dst.input_tokens.saturating_add(src.input_tokens);
    dst.output_tokens = dst.output_tokens.saturating_add(src.output_tokens);
    dst.cache_read_tokens = dst.cache_read_tokens.saturating_add(src.cache_read_tokens);
    dst.cache_write_tokens = dst.cache_write_tokens.saturating_add(src.cache_write_tokens);
    dst.reasoning_tokens = dst.reasoning_tokens.saturating_add(src.reasoning_tokens);
    dst.usage_reported |= src.usage_reported;
}

/// Unified multi-factor memory recall across workspace, session, default, and intelligence namespaces:
/// - Uses bilingual CJK 2-gram + FTS5 hybrid scoring (`store.search_memory_scored`)
/// - Enforces minimum relevance threshold (`>= 0.20`) so weak matches never inject noise
/// - Respects `memory_meta` lifecycle (`superseded_by`, `sensitivity`, `confidence`, `importance`, `pinned`, `access_count`)
/// - Blocks `Sensitive` memories whenever `exclude_sensitive` is true (external/cloud routes)
/// - Enforces strict token budget `max_tokens` and records recall access telemetry.
fn recall_scoped_memories(
    store: &Store,
    query: &str,
    workspace_root: &Path,
    session_id: &str,
    limit: usize,
    max_tokens: usize,
    exclude_sensitive: bool,
) -> Vec<MemoryItem> {
    let ws_ns = workspace_memory_namespace(workspace_root);
    let session_ns = format!("session:{session_id}");
    let namespaces = [
        ws_ns.as_str(),
        session_ns.as_str(),
        "default",
        "intelligence:memory",
    ];
    let fetch_cap = limit.saturating_mul(6).clamp(24, 120);
    let Ok(candidates) = store.search_memory_scored(query, Some(&namespaces), fetch_cap) else {
        return Vec::new();
    };
    let now = now_ms();
    let mut ranked: Vec<(MemoryItem, Value, f64)> = Vec::new();

    for (item, rel) in candidates {
        if rel < 0.20 {
            continue;
        }
        if item.namespace == "code_memory" || item.tags.iter().any(|t| t == "code_memory") {
            continue;
        }
        if item
            .tags
            .iter()
            .any(|t| t.starts_with("ws:") && t != &ws_ns)
        {
            continue;
        }

        let meta_val = store
            .get_module_record::<Value>("memory_meta", &item.id)
            .ok()
            .flatten()
            .unwrap_or_else(|| json!({}));
        // Never recall superseded/tombstoned memories!
        if meta_val
            .get("superseded_by")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty())
        {
            continue;
        }
        let sensitivity = meta_val
            .get("sensitivity")
            .and_then(|v| v.as_str())
            .unwrap_or("normal");
        if exclude_sensitive && sensitivity.eq_ignore_ascii_case("sensitive") {
            continue;
        }
        let confidence = meta_val
            .get("confidence")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.8)
            .clamp(0.0, 1.0);
        if confidence < 0.35 {
            continue;
        }
        let importance = meta_val
            .get("importance")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.55)
            .clamp(0.0, 1.0);
        let pinned = meta_val
            .get("pinned")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let access_count = meta_val
            .get("access_count")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        let age_days = ((now.saturating_sub(item.updated_at_ms)).max(0) as f64) / 86_400_000.0;
        let recency = if pinned {
            1.0
        } else {
            0.45 + 0.55 * 0.5_f64.powf(age_days / 45.0)
        };
        let ns_boost = if item.namespace == ws_ns || item.namespace == session_ns {
            1.15
        } else {
            1.0
        };
        let access_boost = (1.0 + ((access_count as f64) + 1.0).ln() * 0.08).min(1.25);
        let pin_boost = if pinned { 1.20 } else { 1.0 };
        let final_score = rel
            * recency
            * (0.65 + 0.55 * importance)
            * (0.55 + 0.45 * confidence)
            * access_boost
            * pin_boost
            * ns_boost;
        ranked.push((item, meta_val, final_score));
    }

    ranked.sort_by(|a, b| {
        b.2.partial_cmp(&a.2)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.0.updated_at_ms.cmp(&a.0.updated_at_ms))
    });

    let mut out = Vec::new();
    let mut used_tokens = 0usize;
    let mut seen = BTreeSet::new();
    for (item, mut meta_val, _) in ranked {
        if out.len() >= limit {
            break;
        }
        if !seen.insert(item.id.clone()) {
            continue;
        }
        let item_tokens =
            estimate_text_tokens(&item.title) + estimate_text_tokens(&item.content) + 12;
        if !out.is_empty() && used_tokens.saturating_add(item_tokens) > max_tokens {
            continue;
        }
        used_tokens = used_tokens.saturating_add(item_tokens);
        if let Some(obj) = meta_val.as_object_mut() {
            let next_count = obj
                .get("access_count")
                .and_then(|v| v.as_u64())
                .unwrap_or(0)
                .saturating_add(1);
            obj.insert("access_count".into(), json!(next_count));
            obj.insert("last_accessed_ms".into(), json!(now));
            let _ = store.put_module_record("memory_meta", &item.id, &meta_val);
        }
        out.push(item);
    }
    out
}

/// Deterministic zero-latency Pre-Compaction Memory Flush:
/// extracts explicit user preferences, constraints, and decisions from messages about to be
/// folded in Tier-2 compaction and consolidates them (deduped via `bilingual_jaccard`) into SQLite.
fn flush_durable_memories_before_fold(
    store: &Store,
    workspace_ns: &str,
    session_id: &str,
    slice: &[HistoryMessage],
) {
    let mut flushed = 0usize;
    for msg in slice {
        if flushed >= 5 {
            break;
        }
        let HistoryMessage::User { content, .. } = msg else {
            continue;
        };
        let trimmed = content.trim();
        if trimmed.starts_with("<compacted_history_summary>") || trimmed.chars().count() < 12 {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let kind = if lower.contains("prefer ")
            || lower.contains("always use")
            || lower.contains("never use")
            || lower.contains("remember that")
            || lower.contains("from now on")
            || trimmed.contains("记住")
            || trimmed.contains("偏好")
            || trimmed.contains("以后都")
            || trimmed.contains("统一使用")
            || trimmed.contains("不要用")
        {
            "preference"
        } else if lower.contains("decided ")
            || lower.contains("we chose ")
            || trimmed.contains("决定")
            || trimmed.contains("方案确定")
        {
            "decision"
        } else {
            continue;
        };

        let clean = nola_llm::PrivacyRedactor::redact_text(trimmed);
        let title: String = clean
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("User directive")
            .trim()
            .chars()
            .take(80)
            .collect();
        let body: String = clean.chars().take(600).collect();
        if title.is_empty() || body.is_empty() {
            continue;
        }
        let ts = now_ms();
        let existing = store
            .search_memory(&format!("{title} {body}"), Some(workspace_ns), 6)
            .unwrap_or_default();
        let mut matched_id: Option<String> = None;
        let mut created_at_ms = ts;
        let mut supersedes: Vec<String> = Vec::new();
        for cand in existing {
            if cand.title.trim().eq_ignore_ascii_case(title.trim())
                || bilingual_jaccard(
                    &format!("{} {}", cand.title, cand.content),
                    &format!("{title} {body}"),
                ) >= 0.45
            {
                matched_id = Some(cand.id.clone());
                created_at_ms = cand.created_at_ms;
                supersedes.push(cand.id);
                break;
            }
        }
        let id = matched_id.unwrap_or_else(new_id);
        let item = MemoryItem {
            id: id.clone(),
            namespace: workspace_ns.to_string(),
            title,
            content: body,
            tags: vec!["pre_compaction_flush".into(), workspace_ns.to_string()],
            created_at_ms,
            updated_at_ms: ts,
        };
        if store.upsert_memory(&item).is_ok() {
            let meta = json!({
                "owner": "user",
                "scope": format!("conversation:{session_id}"),
                "kind": kind,
                "confidence": 0.85,
                "importance": 0.82,
                "sensitivity": "normal",
                "provenance": {
                    "source": "pre_compaction_flush",
                    "session_id": session_id,
                    "supersedes": supersedes
                },
                "access_count": 0,
                "pinned": false
            });
            let _ = store.put_module_record("memory_meta", &id, &meta);
            flushed += 1;
        }
    }
}

fn format_compaction_transcript_entry(msg: &HistoryMessage, concise_retry: bool) -> String {
    match msg {
        HistoryMessage::User { content, .. } => {
            let snippet: String = content
                .chars()
                .take(if concise_retry { 600 } else { 1_200 })
                .collect();
            format!("USER: {snippet}")
        }
        HistoryMessage::Assistant {
            content,
            tool_calls,
            ..
        } => {
            let snippet: String = content
                .chars()
                .take(if concise_retry { 500 } else { 1_000 })
                .collect();
            if tool_calls.is_empty() {
                format!("ASSISTANT: {snippet}")
            } else {
                let names: Vec<&str> = tool_calls.iter().map(|tc| tc.name.as_str()).collect();
                format!("ASSISTANT [tools: {}]: {snippet}", names.join(", "))
            }
        }
        HistoryMessage::Tool {
            tool_name,
            payload,
            is_error,
            ..
        } => {
            let snippet: String = payload
                .to_model_string()
                .chars()
                .take(if concise_retry { 300 } else { 600 })
                .collect();
            let status = if *is_error { "ERR" } else { "OK" };
            format!("TOOL({tool_name}, {status}): {snippet}")
        }
    }
}

fn build_compaction_summary_request(
    slice: &[HistoryMessage],
    concise_retry: bool,
    limit: usize,
) -> StructuredModelRequest {
    // Bidirectional head + tail sampling: preserve the earliest ~30% (original goal,
    // prior summary, initial constraints) AND the newest ~70% (latest discoveries, edits,
    // and errors right before the retained tail) so critical recent progress is NEVER dropped!
    let max_transcript_chars = if concise_retry { 12_000 } else { 24_000 };
    let entries: Vec<String> = slice
        .iter()
        .map(|m| format_compaction_transcript_entry(m, concise_retry))
        .collect();
    let total_all_chars: usize = entries.iter().map(String::len).sum();
    let lines: Vec<String> = if total_all_chars <= max_transcript_chars {
        entries
    } else {
        let head_budget = (max_transcript_chars * 30) / 100;
        let tail_budget = max_transcript_chars.saturating_sub(head_budget);
        let mut head_lines = Vec::new();
        let mut head_chars = 0usize;
        let mut head_end = 0usize;
        for (idx, entry) in entries.iter().enumerate() {
            if !head_lines.is_empty() && head_chars.saturating_add(entry.len()) > head_budget {
                break;
            }
            head_chars = head_chars.saturating_add(entry.len());
            head_lines.push(entry.clone());
            head_end = idx + 1;
        }

        let mut tail_rev = Vec::new();
        let mut tail_chars = 0usize;
        let mut tail_start = entries.len();
        for idx in (head_end..entries.len()).rev() {
            let entry = &entries[idx];
            if !tail_rev.is_empty() && tail_chars.saturating_add(entry.len()) > tail_budget {
                break;
            }
            tail_chars = tail_chars.saturating_add(entry.len());
            tail_rev.push(entry.clone());
            tail_start = idx;
        }
        tail_rev.reverse();

        let omitted = tail_start.saturating_sub(head_end);
        let mut combined = head_lines;
        if omitted > 0 {
            combined.push(format!(
                "... [{omitted} middle messages omitted for summary budget; preserve both original goal above and latest progress below] ..."
            ));
        }
        combined.extend(tail_rev);
        combined
    };
    let transcript = lines.join("\n");
    let sys_text = if concise_retry {
        "Previous summary exceeded output length or emitted no final text. Output ONLY a terse plain-text handoff under 400 words directly in the main response (no reasoning preamble) covering: (1) Goal & Constraints, (2) Files Modified, (3) Active Errors/output_ids, (4) Latest Progress & Next Step."
    } else {
        "You are a concise working-state compactor. Summarize the earlier conversation history into a compact, factual handoff preserving: (1) original user goal & explicit constraints, (2) files read/modified (exact paths), (3) key commands/outputs/errors and any output_id references, and (4) latest progress and next steps. Do not invent facts."
    };
    StructuredModelRequest {
        frozen_system_prefix: vec![FrozenSystemBlock {
            id: "compaction_summarizer".into(),
            text: format!("{sys_text} Aim to halve the entire prior request including its fixed instructions, tools and retained messages. Limit the summary to {limit} tokens."),
        }],
        prefix_stable_tools: Vec::new(),
        history: vec![HistoryMessage::User {
            content: format!(
                "Compact these {} earlier conversation messages into a dense working-state summary:\n\n{transcript}",
                slice.len()
            ),
            media: Vec::new(),
        }],
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: limit,
        json_schema: None,
    }
}

fn compaction_summary_route(route: &ModelRouteConfig) -> ModelRouteConfig {
    let mut summary_route = route.clone();
    summary_route.reasoning_effort = Some("none".into());
    summary_route.capabilities.reasoning = false;
    summary_route
}

fn compaction_summary_call_params(cancel: Option<Arc<AtomicBool>>) -> CallParams {
    CallParams {
        generation: GenerationParams {
            thinking_budget: Some(0),
            ..Default::default()
        },
        fallbacks: Vec::new(),
        cancel,
        on_stream_reset: None,
        on_retry: None,
        before_send: None,
    }
}

fn accept_compaction_summary(resp: &NormalizedModelResponse) -> Option<String> {
    if resp.stop_reason == ModelStopReason::OutputLimit {
        return None;
    }
    let trimmed = resp.content.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn summarize_history_with_caller(
    caller: &dyn ModelCaller,
    route: &ModelRouteConfig,
    slice: &[HistoryMessage],
    limit: usize,
    cancel: Option<Arc<AtomicBool>>,
) -> Option<String> {
    if slice.is_empty() {
        return None;
    }
    let summary_route = compaction_summary_route(route);
    for concise_retry in [false, true] {
        let req = build_compaction_summary_request(slice, concise_retry, limit);
        let params = compaction_summary_call_params(cancel.clone());
        let resp = caller
            .call_cancellable(&summary_route, &req, &params, false, &mut |_| {})
            .ok()?;
        if let Some(summary) = accept_compaction_summary(&resp) {
            return Some(summary);
        }
    }
    None
}

fn summarize_history_with_llm_client(
    client: &LlmClient,
    route: &ModelRouteConfig,
    slice: &[HistoryMessage],
    limit: usize,
) -> Option<String> {
    if slice.is_empty() || route.model.trim().is_empty() || route.endpoint.trim().is_empty() {
        return None;
    }
    let summary_route = compaction_summary_route(route);
    for concise_retry in [false, true] {
        let req = build_compaction_summary_request(slice, concise_retry, limit);
        let params = compaction_summary_call_params(None);
        let resp = client
            .complete_with_call_params(&summary_route, &req, &params, false, &mut |_| {})
            .ok()?;
        if let Some(summary) = accept_compaction_summary(&resp) {
            return Some(summary);
        }
    }
    None
}

fn extract_compacted_summary(history: &[HistoryMessage]) -> Option<String> {
    let HistoryMessage::User { content, .. } = history.first()? else {
        return None;
    };
    let trimmed = content.trim();
    trimmed
        .strip_prefix("<compacted_history_summary>")
        .and_then(|s| s.strip_suffix("</compacted_history_summary>"))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Recursively validate a JSON output string against a JSON Schema subset supporting
/// `type`, `required`, `properties`, `enum`, `additionalProperties`, and `items`.
pub fn validate_json_output(raw: &str, schema: &Value) -> Result<(), AgentError> {
    let parsed: Value = serde_json::from_str(raw.trim()).map_err(|e| {
        AgentError::SchemaValidation(format!("final output is not valid JSON: {e}"))
    })?;
    validate_json_value(&parsed, schema, "$")
}

fn json_value_matches_type(val: &Value, expected: &str) -> bool {
    match expected {
        "object" => val.is_object(),
        "array" => val.is_array(),
        "string" => val.is_string(),
        "boolean" => val.is_boolean(),
        "null" => val.is_null(),
        "number" => val.is_number(),
        "integer" => match val {
            Value::Number(n) => {
                n.is_i64()
                    || n.is_u64()
                    || n.as_f64()
                        .is_some_and(|f| f.is_finite() && f.fract() == 0.0)
            }
            _ => false,
        },
        _ => true,
    }
}

fn validate_json_value(val: &Value, schema: &Value, path: &str) -> Result<(), AgentError> {
    let Some(schema_obj) = schema.as_object() else {
        if let Some(false) = schema.as_bool() {
            return Err(AgentError::SchemaValidation(format!(
                "{path}: value disallowed by false schema"
            )));
        }
        return Ok(());
    };

    // 1. `type` (string or array of allowed type names)
    if let Some(type_spec) = schema_obj.get("type") {
        let matched = match type_spec {
            Value::String(expected) => json_value_matches_type(val, expected),
            Value::Array(types) => types
                .iter()
                .filter_map(|t| t.as_str())
                .any(|expected| json_value_matches_type(val, expected)),
            _ => true,
        };
        if !matched {
            return Err(AgentError::SchemaValidation(format!(
                "{path}: expected type {type_spec}, got {val}"
            )));
        }
    }

    // 2. `enum`
    if let Some(enum_vals) = schema_obj.get("enum").and_then(|v| v.as_array()) {
        if !enum_vals.iter().any(|allowed| allowed == val) {
            return Err(AgentError::SchemaValidation(format!(
                "{path}: value {val} is not in allowed enum {enum_vals:?}"
            )));
        }
    }

    // 3. Object constraints (`required`, `properties`, `additionalProperties`)
    let has_object_constraints = schema_obj.contains_key("required")
        || schema_obj.contains_key("properties")
        || schema_obj.contains_key("additionalProperties");
    if has_object_constraints {
        if let Some(obj) = val.as_object() {
            if let Some(required) = schema_obj.get("required").and_then(|v| v.as_array()) {
                for key in required.iter().filter_map(|v| v.as_str()) {
                    if !obj.contains_key(key) {
                        return Err(AgentError::SchemaValidation(format!(
                            "{path}: JSON output missing required field '{key}'"
                        )));
                    }
                }
            }
            let props = schema_obj.get("properties").and_then(|v| v.as_object());
            if let Some(props_map) = props {
                for (prop_name, prop_schema) in props_map {
                    if let Some(prop_val) = obj.get(prop_name) {
                        let child_path = format!("{path}.{prop_name}");
                        validate_json_value(prop_val, prop_schema, &child_path)?;
                    }
                }
            }
            if let Some(addl) = schema_obj.get("additionalProperties") {
                for (k, v) in obj {
                    let declared = props.is_some_and(|p| p.contains_key(k));
                    if declared {
                        continue;
                    }
                    let child_path = format!("{path}.{k}");
                    match addl {
                        Value::Bool(false) => {
                            return Err(AgentError::SchemaValidation(format!(
                                "{child_path}: additional property '{k}' is not allowed"
                            )));
                        }
                        Value::Bool(true) => {}
                        sub_schema => validate_json_value(v, sub_schema, &child_path)?,
                    }
                }
            }
        } else if schema_obj.get("required").and_then(|v| v.as_array()).is_some() {
            return Err(AgentError::SchemaValidation(format!(
                "{path}: expected JSON object matching schema"
            )));
        }
    }

    // 4. Array constraints (`items`)
    if let Some(items_schema) = schema_obj.get("items") {
        if let Some(arr) = val.as_array() {
            match items_schema {
                Value::Array(tuple_schemas) => {
                    for (idx, (elem, elem_schema)) in
                        arr.iter().zip(tuple_schemas.iter()).enumerate()
                    {
                        let child_path = format!("{path}[{idx}]");
                        validate_json_value(elem, elem_schema, &child_path)?;
                    }
                }
                sub_schema => {
                    for (idx, elem) in arr.iter().enumerate() {
                        let child_path = format!("{path}[{idx}]");
                        validate_json_value(elem, sub_schema, &child_path)?;
                    }
                }
            }
        }
    }

    Ok(())
}

fn update_trailing_newlines(trailing: &mut usize, chunk: &str) {
    if chunk.is_empty() {
        return;
    }
    if chunk.chars().all(|c| c == '\n') {
        *trailing = trailing.saturating_add(chunk.chars().count());
    } else {
        *trailing = chunk.chars().rev().take_while(|&c| c == '\n').count();
    }
}

fn emit_step_text_delta(
    delta: String,
    prior_trailing: Option<usize>,
    step_streamed: &mut bool,
    step_trailing: &mut usize,
    on_event: &mut impl FnMut(AgentEvent),
) {
    if delta.is_empty() {
        return;
    }
    if !*step_streamed {
        if let Some(prev_trailing) = prior_trailing {
            let leading = delta.chars().take_while(|&c| c == '\n').count();
            let needed = 2usize.saturating_sub(prev_trailing.saturating_add(leading));
            if needed > 0 {
                on_event(AgentEvent::TextDelta {
                    delta: "\n".repeat(needed),
                });
            }
        }
        *step_streamed = true;
    }
    update_trailing_newlines(step_trailing, &delta);
    on_event(AgentEvent::TextDelta { delta });
}

fn push_or_merge_assistant_history(
    history: &mut Vec<HistoryMessage>,
    content: String,
    reasoning: Option<String>,
    tool_calls: Vec<nola_types::ModelToolCall>,
    continuation: Option<nola_types::ProviderContinuation>,
) {
    if let Some(HistoryMessage::Assistant {
        content: prev_content,
        reasoning: prev_reasoning,
        tool_calls: prev_tool_calls,
        continuation: prev_continuation,
    }) = history.last_mut()
    {
        if prev_tool_calls.is_empty() {
            if prev_content.trim().is_empty() {
                *prev_content = content;
                *prev_reasoning = reasoning;
                *prev_tool_calls = tool_calls;
                *prev_continuation = continuation;
                return;
            }

            let prev_text_snapshot = prev_content.clone();
            *prev_continuation = match (prev_continuation.take(), continuation) {
                (Some(mut prev_c), Some(next_c))
                    if prev_c.protocol == next_c.protocol && prev_c.model == next_c.model =>
                {
                    prev_c.items.extend(next_c.items);
                    if prev_c.protocol == nola_types::ModelProtocol::AnthropicMessages {
                        let (mut thinking, other): (Vec<Value>, Vec<Value>) =
                            prev_c.items.into_iter().partition(|b| {
                                matches!(
                                    b.get("type").and_then(|v| v.as_str()),
                                    Some("thinking" | "redacted_thinking")
                                )
                            });
                        thinking.extend(other);
                        prev_c.items = thinking;
                    }
                    if next_c.response_id.is_some() {
                        prev_c.response_id = next_c.response_id;
                    }
                    Some(prev_c)
                }
                (None, Some(mut next_c))
                    if next_c.protocol == nola_types::ModelProtocol::AnthropicMessages =>
                {
                    let (mut thinking, other): (Vec<Value>, Vec<Value>) =
                        next_c.items.into_iter().partition(|b| {
                            matches!(
                                b.get("type").and_then(|v| v.as_str()),
                                Some("thinking" | "redacted_thinking")
                            )
                        });
                    thinking.push(serde_json::json!({
                        "type": "text",
                        "text": prev_text_snapshot
                    }));
                    thinking.extend(other);
                    next_c.items = thinking;
                    Some(next_c)
                }
                _ => None,
            };

            if !content.trim().is_empty() {
                *prev_content = join_assistant_segments(&[prev_text_snapshot, content]);
            }
            if let Some(new_r) = reasoning.filter(|s| !s.trim().is_empty()) {
                match prev_reasoning {
                    Some(existing_r) if !existing_r.trim().is_empty() => {
                        *existing_r = join_assistant_segments(&[existing_r.clone(), new_r]);
                    }
                    _ => *prev_reasoning = Some(new_r),
                }
            }
            prev_tool_calls.extend(tool_calls);
            return;
        }
    }

    history.push(HistoryMessage::Assistant {
        content,
        reasoning,
        tool_calls,
        continuation,
    });
}

fn join_assistant_segments(segments: &[String]) -> String {
    let mut out = String::new();
    for seg in segments {
        if seg.trim().is_empty() {
            continue;
        }
        if !out.is_empty() {
            let trailing = out.chars().rev().take_while(|&c| c == '\n').count();
            let leading = seg.chars().take_while(|&c| c == '\n').count();
            let needed = 2usize.saturating_sub(trailing.saturating_add(leading));
            for _ in 0..needed {
                out.push('\n');
            }
        }
        out.push_str(seg);
    }
    out
}

#[cfg(test)]
mod multi_step_text_tests {
    use super::*;
    use nola_types::{ModelCapabilities, ModelProtocol, ModelToolCall, PermissionProfile};

    struct StreamingMultiStepCaller {
        responses: Mutex<Vec<NormalizedModelResponse>>,
    }

    impl ModelCaller for StreamingMultiStepCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            stream: bool,
            on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            let resp = self.responses.lock().unwrap().remove(0);
            if stream && !resp.content.is_empty() {
                on_delta(ModelStreamDelta::Text(resp.content.clone()));
            }
            Ok(resp)
        }
    }

    #[test]
    fn multi_step_assistant_markdown_before_tool_calls_is_preserved_in_stream_and_final_text() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path());
        let store = Store::open_in_memory().unwrap();
        let step1_md = "## Report\n| Metric | Value |\n|---|---|\n| Latency | 12ms |\n\n```rust\nfn ok() -> bool { true }\n```";
        let step2_md = "Interactive summary rendered cleanly.";
        let caller = Arc::new(StreamingMultiStepCaller {
            responses: Mutex::new(vec![
                NormalizedModelResponse {
                    response_id: Some("r1".into()),
                    response_model: Some("mock".into()),
                    content: step1_md.into(),
                    reasoning: None,
                    tool_calls: vec![ModelToolCall {
                        call_id: "call_1".into(),
                        name: "write_file".into(),
                        arguments: json!({"path": "out.txt", "content": "ok"}),
                    }],
                    stop_reason: ModelStopReason::ToolCalls,
                    usage: TokenUsage::default(),
                    continuation: None,
                },
                NormalizedModelResponse {
                    response_id: Some("r2".into()),
                    response_model: Some("mock".into()),
                    content: step2_md.into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                },
            ]),
        });
        let engine = AgentEngine::new(
            store.clone(),
            Arc::new(ToolRegistry::with_builtin_tools()),
            caller,
        );
        let mut streamed = String::new();
        let mut turn_completed_text = String::new();
        let res = engine
            .run(
                &ctx,
                "Generate report",
                AgentRunConfig {
                    session_id: Some("sess-multistep".into()),
                    resume: false,
                    route: ModelRouteConfig {
                        connection_id: "mock".into(),
                        protocol: ModelProtocol::OpenAiChat,
                        endpoint: "http://127.0.0.1:1/v1".into(),
                        api_key: String::new(),
                        model: "mock-model".into(),
                        context_window: 32_768,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(4096),
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: ModelCapabilities::default(),
                    },
                    frozen_system_blocks: vec![FrozenSystemBlock {
                        id: "sys".into(),
                        text: "System".into(),
                    }],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 5,
                    force_tool_set: ForceToolSet::Auto,
                    stream: true,
                    json_schema: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |ev| match ev {
                    AgentEvent::TextDelta { delta } => streamed.push_str(&delta),
                    AgentEvent::TurnCompleted { final_text, .. } => {
                        turn_completed_text = final_text;
                    }
                    _ => {}
                },
            )
            .unwrap();

        let expected = format!("{step1_md}\n\n{step2_md}");
        assert_eq!(streamed, expected);
        assert_eq!(res.final_text, expected);
        assert_eq!(turn_completed_text, expected);
    }

    #[test]
    fn gemini_context_overflow_error_patterns_are_detected() {
        for msg in [
            "The input token count (1050000) exceeds the maximum number of tokens allowed (1048576).",
            "InvalidArgument: token count exceeds model limit",
            "error: max_tokens_exceeded",
            "Request payload size exceeds the limit: 20971520 bytes.",
        ] {
            assert!(
                is_context_overflow_error(&LlmError::Status {
                    status: 400,
                    body: msg.into(),
                }),
                "should detect overflow: {msg}"
            );
        }
        assert!(!is_context_overflow_error(&LlmError::Status {
            status: 401,
            body: "invalid api key".into(),
        }));
    }

    #[test]
    fn output_limit_and_empty_retry_do_not_leave_consecutive_assistants() {
        let mut history = vec![HistoryMessage::User {
            content: "Write a long answer".into(),
            media: vec![],
        }];
        push_or_merge_assistant_history(&mut history, "Part 1".into(), None, vec![], None);
        push_or_merge_assistant_history(
            &mut history,
            "Part 2".into(),
            Some("thought".into()),
            vec![],
            Some(nola_types::ProviderContinuation {
                protocol: ModelProtocol::AnthropicMessages,
                model: "claude-sonnet".into(),
                response_id: Some("r2".into()),
                items: vec![
                    serde_json::json!({"type": "thinking", "thinking": "thought", "signature": "s1"}),
                    serde_json::json!({"type": "text", "text": "Part 2"}),
                ],
            }),
        );
        assert_eq!(history.len(), 2, "must not leave consecutive Assistant messages");
        match &history[1] {
            HistoryMessage::Assistant {
                content,
                continuation,
                ..
            } => {
                assert_eq!(content, "Part 1\n\nPart 2");
                let items = &continuation.as_ref().unwrap().items;
                assert_eq!(items[0]["type"], "thinking");
                assert_eq!(items[1]["type"], "text");
                assert_eq!(items[1]["text"], "Part 1");
                assert_eq!(items[2]["type"], "text");
                assert_eq!(items[2]["text"], "Part 2");
            }
            other => panic!("expected Assistant, got {other:?}"),
        }

        // Empty whitespace-only trailing Assistant is replaced cleanly
        let mut history2 = vec![
            HistoryMessage::User {
                content: "Hi".into(),
                media: vec![],
            },
            HistoryMessage::Assistant {
                content: "   ".into(),
                reasoning: Some("stale".into()),
                tool_calls: vec![],
                continuation: None,
            },
        ];
        push_or_merge_assistant_history(&mut history2, "Real answer".into(), None, vec![], None);
        assert_eq!(history2.len(), 2);
        match &history2[1] {
            HistoryMessage::Assistant { content, .. } => assert_eq!(content, "Real answer"),
            other => panic!("expected Assistant, got {other:?}"),
        }
    }

    #[test]
    fn placeholder_titles_are_replaced_on_first_user_message_while_custom_titles_persist() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let tools = Arc::new(ToolRegistry::with_builtin_tools());
        let ctx = ToolContext::new(dir.path());

        for (idx, placeholder) in ["", "New Conversation", "新对话", "新對話"]
            .iter()
            .enumerate()
        {
            let sid = format!("sess-placeholder-{idx}");
            store
                .upsert_session(&Session {
                    id: sid.clone(),
                    title: (*placeholder).into(),
                    workspace_root: dir.path().display().to_string(),
                    model_connection: None,
                    model_id: None,
                    created_at_ms: 1,
                    updated_at_ms: 1,
                })
                .unwrap();
            let caller = Arc::new(StreamingMultiStepCaller {
                responses: Mutex::new(vec![NormalizedModelResponse {
                    response_id: Some("r1".into()),
                    response_model: Some("mock-model".into()),
                    content: "ok".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                }]),
            });
            let engine = AgentEngine::new(store.clone(), Arc::clone(&tools), caller);
            let _ = engine
                .run(
                    &ctx,
                    "Fix login timeout bug",
                    AgentRunConfig {
                        session_id: Some(sid.clone()),
                        resume: true,
                        route: ModelRouteConfig {
                            connection_id: "mock".into(),
                            protocol: ModelProtocol::OpenAiChat,
                            endpoint: "http://127.0.0.1:1/v1".into(),
                            api_key: String::new(),
                            model: "mock-model".into(),
                            context_window: 32_768,
                            compact_threshold_tokens: None,
                            max_output_tokens: Some(4096),
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            prompt_cache_key: None,
                            capabilities: ModelCapabilities::default(),
                        },
                        frozen_system_blocks: vec![],
                        host_capabilities: HostCapabilities::default(),
                        policy: EffectivePolicy {
                            profile: PermissionProfile::AllowAll,
                            workspace_trusted: true,
                            network_allowed: true,
                            rules: vec![],
                            plan_mode: false,
                        },
                        hooks: HookRunner::default(),
                        approval: None,
                        max_steps: 2,
                        force_tool_set: ForceToolSet::Auto,
                        stream: false,
                        json_schema: None,
                        cancel: Arc::new(AtomicBool::new(false)),
                        auto_recall_memory: false,
                        inbox: None,
                    },
                    |_| {},
                )
                .unwrap();
            let updated = store.get_session(&sid).unwrap().unwrap();
            assert_eq!(
                updated.title, "Fix login timeout bug",
                "placeholder '{placeholder}' should be auto-titled"
            );
        }

        // Custom title must be preserved
        let custom_sid = "sess-custom-title";
        store
            .upsert_session(&Session {
                id: custom_sid.into(),
                title: "My Custom Title".into(),
                workspace_root: dir.path().display().to_string(),
                model_connection: None,
                model_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();
        let caller = Arc::new(StreamingMultiStepCaller {
            responses: Mutex::new(vec![NormalizedModelResponse {
                response_id: Some("r1".into()),
                response_model: Some("mock-model".into()),
                content: "ok".into(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            }]),
        });
        let engine = AgentEngine::new(store.clone(), tools, caller);
        let _ = engine
            .run(
                &ctx,
                "Another message",
                AgentRunConfig {
                    session_id: Some(custom_sid.into()),
                    resume: true,
                    route: ModelRouteConfig {
                        connection_id: "mock".into(),
                        protocol: ModelProtocol::OpenAiChat,
                        endpoint: "http://127.0.0.1:1/v1".into(),
                        api_key: String::new(),
                        model: "mock-model".into(),
                        context_window: 32_768,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(4096),
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: ModelCapabilities::default(),
                    },
                    frozen_system_blocks: vec![],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 2,
                    force_tool_set: ForceToolSet::Auto,
                    stream: false,
                    json_schema: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(
            store.get_session(custom_sid).unwrap().unwrap().title,
            "My Custom Title"
        );
    }

    struct OverflowThenFailCaller {
        calls: Mutex<usize>,
    }

    impl ModelCaller for OverflowThenFailCaller {
        fn call(
            &self,
            route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            stream: bool,
            on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            self.call_cancellable(route, req, &CallParams::default(), stream, on_delta)
        }

        fn call_cancellable(
            &self,
            _route: &ModelRouteConfig,
            _request: &StructuredModelRequest,
            _params: &CallParams,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            let mut n = self.calls.lock().unwrap();
            *n += 1;
            if *n == 1 {
                Err(LlmError::Status {
                    status: 400,
                    body: "The input token count exceeds the maximum number of tokens".into(),
                })
            } else {
                Err(LlmError::Status {
                    status: 503,
                    body: "upstream temporarily unavailable".into(),
                })
            }
        }
    }

    #[test]
    fn reactive_compaction_persists_history_even_when_retry_fails() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let sid = "sess-overflow-persist";
        let big = "x".repeat(7000);
        let initial_history: Vec<HistoryMessage> = (0..16)
            .flat_map(|i| {
                vec![
                    HistoryMessage::User {
                        content: format!("User message {i}: {big}"),
                        media: vec![],
                    },
                    HistoryMessage::Assistant {
                        content: format!("Assistant reply {i}: {big}"),
                        reasoning: None,
                        tool_calls: vec![],
                        continuation: None,
                    },
                ]
            })
            .collect();
        let initial_tokens = crate::compaction::estimate_history_tokens(&initial_history);
        store
            .set_kv(
                &format!("session_state:{sid}"),
                &serde_json::to_value(PersistedSessionState {
                    history: initial_history,
                    policy: EffectivePolicy::default(),
                    activated_tools: vec![],
                    usage: TokenUsage::default(),
                    revision: 1,
                    token_calibration: 1.0,
                    effective_context_window: None,
                    effective_context_model: None,
                })
                .unwrap(),
            )
            .unwrap();
        store
            .upsert_session(&Session {
                id: sid.into(),
                title: "Overflow Test".into(),
                workspace_root: dir.path().display().to_string(),
                model_connection: None,
                model_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();

        let caller = Arc::new(OverflowThenFailCaller {
            calls: Mutex::new(0),
        });
        let tools = Arc::new(ToolRegistry::with_builtin_tools());
        let engine = AgentEngine::new(store.clone(), tools, caller);
        let ctx = ToolContext::new(dir.path());
        let err = engine
            .run(
                &ctx,
                "Trigger overflow",
                AgentRunConfig {
                    session_id: Some(sid.into()),
                    resume: true,
                    route: ModelRouteConfig {
                        connection_id: "mock".into(),
                        protocol: ModelProtocol::Gemini,
                        endpoint: "http://127.0.0.1:1/v1".into(),
                        api_key: String::new(),
                        model: "gemini-2.5-pro".into(),
                        context_window: 100_000,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(4096),
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: ModelCapabilities::default(),
                    },
                    frozen_system_blocks: vec![],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 2,
                    force_tool_set: ForceToolSet::Auto,
                    stream: false,
                    json_schema: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |_| {},
            )
            .expect_err("retry should fail with 503");
        assert!(
            matches!(err, AgentError::Llm(LlmError::Status { status: 503, .. })),
            "expected 503 on retry failure, got: {err:?}"
        );

        let saved = store
            .get_kv(&format!("session_state:{sid}"))
            .unwrap()
            .unwrap();
        let saved_state: PersistedSessionState = serde_json::from_value(saved).unwrap();
        let saved_tokens = crate::compaction::estimate_history_tokens(&saved_state.history);
        assert!(
            saved_state.revision > 1 && saved_tokens < initial_tokens,
            "compacted history must be persisted even when retry fails (rev={}, tokens before={initial_tokens}, after={saved_tokens})",
            saved_state.revision
        );
    }

    #[test]
    fn p1_09_filter_media_for_route_allows_audio_when_protocol_supports_it() {
        let audio = MediaAttachment {
            mime_type: "audio/mp3".into(),
            bytes_base64: "AAAA".into(),
            filename: "clip.mp3".into(),
            raw_bytes_len: 3,
            sha256: "abc".into(),
        };
        let mut gemini_route = ModelRouteConfig {
            connection_id: "gemini".into(),
            protocol: ModelProtocol::Gemini,
            endpoint: "https://generativelanguage.googleapis.com".into(),
            api_key: "k".into(),
            model: "gemini-2.5-flash".into(),
            context_window: 128_000,
            compact_threshold_tokens: None,
            max_output_tokens: Some(4_096),
            temperature: None,
            top_p: None,
            top_k: None,
            reasoning_effort: None,
            prompt_cache_key: None,
            capabilities: ModelCapabilities::default(),
        };
        let (accepted, notes) = filter_media_for_route(&[audio.clone()], &gemini_route);
        assert_eq!(accepted.len(), 1, "Gemini must accept supported audio mime");
        assert!(notes.is_empty(), "unexpected notes: {notes:?}");

        gemini_route.protocol = ModelProtocol::AnthropicMessages;
        let (accepted_anth, notes_anth) = filter_media_for_route(&[audio], &gemini_route);
        assert!(accepted_anth.is_empty(), "Anthropic must omit audio mime");
        assert_eq!(notes_anth.len(), 1);
    }

    #[test]
    fn p1_16_anthropic_token_calibration_includes_cache_read_and_write_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let sid = "sess-anth-cal";

        struct TwoStepAnthropicCaller {
            calls: std::sync::atomic::AtomicUsize,
        }
        impl ModelCaller for TwoStepAnthropicCaller {
            fn call(
                &self,
                _route: &ModelRouteConfig,
                _req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // Simulate Anthropic where input_tokens is tiny (10) while cache_read + cache_write
                    // is much larger than our local estimate, pushing token_calibration up.
                    Ok(NormalizedModelResponse {
                        response_id: Some("m1".into()),
                        response_model: Some("claude".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![ModelToolCall {
                            call_id: "tc1".into(),
                            name: "list_dir".into(),
                            arguments: json!({"path": "."}),
                        }],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage {
                            input_tokens: 10,
                            output_tokens: 20,
                            cache_read_tokens: 5_000,
                            cache_write_tokens: 2_000,
                            reasoning_tokens: 0,
                            usage_reported: true,
                        },
                        continuation: None,
                    })
                } else {
                    Ok(NormalizedModelResponse {
                        response_id: Some("m2".into()),
                        response_model: Some("claude".into()),
                        content: "done".into(),
                        reasoning: None,
                        tool_calls: vec![],
                        stop_reason: ModelStopReason::Stop,
                        usage: TokenUsage {
                            input_tokens: 10,
                            output_tokens: 5,
                            cache_read_tokens: 5_000,
                            cache_write_tokens: 0,
                            reasoning_tokens: 0,
                            usage_reported: true,
                        },
                        continuation: None,
                    })
                }
            }
        }

        let engine = AgentEngine::new(
            store,
            Arc::new(ToolRegistry::with_builtin_tools()),
            Arc::new(TwoStepAnthropicCaller {
                calls: std::sync::atomic::AtomicUsize::new(0),
            }),
        );
        let ctx = ToolContext::new(dir.path());
        let res = engine
            .run(
                &ctx,
                "check",
                AgentRunConfig {
                    session_id: Some(sid.into()),
                    resume: false,
                    route: ModelRouteConfig {
                        connection_id: "anthropic".into(),
                        protocol: ModelProtocol::AnthropicMessages,
                        endpoint: "https://api.anthropic.com".into(),
                        api_key: "k".into(),
                        model: "claude-sonnet-4-5".into(),
                        context_window: 128_000,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(4_096),
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: ModelCapabilities::default(),
                    },
                    frozen_system_blocks: vec![],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 4,
                    force_tool_set: ForceToolSet::Auto,
                    stream: false,
                    json_schema: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(res.final_text, "done");
        assert_eq!(res.usage.cache_read_tokens, 10_000);
        assert_eq!(res.usage.cache_write_tokens, 2_000);
    }

    #[test]
    fn p1_17_checkpoint_failure_sets_attempt_cancel_and_aborts_stream_immediately() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let sid = "sess-ckpt-abort";

        struct ConflictOnFirstDeltaCaller {
            store: Store,
            sid: String,
            deltas_emitted: Arc<std::sync::atomic::AtomicUsize>,
            saw_cancel: Arc<AtomicBool>,
        }
        impl ModelCaller for ConflictOnFirstDeltaCaller {
            fn call(
                &self,
                _route: &ModelRouteConfig,
                _req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                unreachable!("call_cancellable should be invoked")
            }

            fn call_cancellable(
                &self,
                _route: &ModelRouteConfig,
                _req: &StructuredModelRequest,
                params: &CallParams,
                _stream: bool,
                on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                // Bump persisted revision out-of-band so the first streaming checkpoint hits StateConflict.
                let key = format!("session_state:{}", self.sid);
                let _ = self.store.set_kv(
                    &key,
                    &serde_json::to_value(PersistedSessionState {
                        history: vec![],
                        policy: EffectivePolicy::default(),
                        activated_tools: vec![],
                        usage: TokenUsage::default(),
                        revision: 99,
                        token_calibration: 1.0,
                        effective_context_window: None,
                        effective_context_model: None,
                    })
                    .unwrap(),
                );
                for i in 0..10 {
                    if params
                        .cancel
                        .as_ref()
                        .is_some_and(|c| c.load(Ordering::SeqCst))
                    {
                        self.saw_cancel.store(true, Ordering::SeqCst);
                        return Err(LlmError::Cancelled);
                    }
                    self.deltas_emitted.fetch_add(1, Ordering::SeqCst);
                    on_delta(ModelStreamDelta::Text(format!("chunk-{i} ")));
                }
                Ok(NormalizedModelResponse {
                    response_id: Some("r1".into()),
                    response_model: Some("m".into()),
                    content: "finished".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                })
            }
        }

        let deltas_emitted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let saw_cancel = Arc::new(AtomicBool::new(false));
        let outer_cancel = Arc::new(AtomicBool::new(false));
        let engine = AgentEngine::new(
            store.clone(),
            Arc::new(ToolRegistry::with_builtin_tools()),
            Arc::new(ConflictOnFirstDeltaCaller {
                store,
                sid: sid.into(),
                deltas_emitted: Arc::clone(&deltas_emitted),
                saw_cancel: Arc::clone(&saw_cancel),
            }),
        );
        let ctx = ToolContext::new(dir.path());
        let err = engine
            .run(
                &ctx,
                "stream",
                AgentRunConfig {
                    session_id: Some(sid.into()),
                    resume: false,
                    route: ModelRouteConfig {
                        connection_id: "openai".into(),
                        protocol: ModelProtocol::OpenAiChat,
                        endpoint: "http://127.0.0.1:9".into(),
                        api_key: "k".into(),
                        model: "gpt-4o".into(),
                        context_window: 128_000,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(1_024),
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: ModelCapabilities::default(),
                    },
                    frozen_system_blocks: vec![],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 2,
                    force_tool_set: ForceToolSet::Auto,
                    stream: true,
                    json_schema: None,
                    cancel: Arc::clone(&outer_cancel),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |_| {},
            )
            .expect_err("checkpoint conflict must abort turn");

        assert!(
            matches!(err, AgentError::ConcurrentSessionConflict { .. }),
            "expected ConcurrentSessionConflict, got {err:?}"
        );
        assert!(
            saw_cancel.load(Ordering::SeqCst),
            "attempt-cancel flag must be set immediately when checkpoint fails"
        );
        assert_eq!(
            deltas_emitted.load(Ordering::SeqCst),
            1,
            "stream must abort right after the first failing checkpoint delta"
        );
        assert!(
            !outer_cancel.load(Ordering::SeqCst),
            "outer cfg.cancel must not be mutated by checkpoint failure"
        );
    }

    #[test]
    fn p1_18_set_workspace_applies_immediately_to_subsequent_tools_in_same_batch() {
        let dir_old = tempfile::tempdir().unwrap();
        let dir_new = tempfile::tempdir().unwrap();
        std::fs::write(dir_old.path().join("marker.txt"), "OLD_WS").unwrap();
        std::fs::write(dir_new.path().join("marker.txt"), "NEW_WS").unwrap();
        let new_ws_str = dir_new.path().display().to_string();

        struct BatchWorkspaceCaller {
            new_ws: String,
            calls: std::sync::atomic::AtomicUsize,
            observed_tool_output: Arc<Mutex<String>>,
        }
        impl ModelCaller for BatchWorkspaceCaller {
            fn call(
                &self,
                _route: &ModelRouteConfig,
                req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    Ok(NormalizedModelResponse {
                        response_id: Some("b1".into()),
                        response_model: Some("m".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![
                            ModelToolCall {
                                call_id: "c_ws".into(),
                                name: "set_workspace".into(),
                                arguments: json!({"path": self.new_ws}),
                            },
                            ModelToolCall {
                                call_id: "c_read".into(),
                                name: "read_file".into(),
                                arguments: json!({"path": "marker.txt"}),
                            },
                        ],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                } else {
                    for msg in &req.history {
                        if let HistoryMessage::Tool {
                            call_id, payload, ..
                        } = msg
                        {
                            if call_id == "c_read" {
                                *self.observed_tool_output.lock().unwrap() =
                                    payload.to_model_string();
                            }
                        }
                    }
                    Ok(NormalizedModelResponse {
                        response_id: Some("b2".into()),
                        response_model: Some("m".into()),
                        content: "switched and read".into(),
                        reasoning: None,
                        tool_calls: vec![],
                        stop_reason: ModelStopReason::Stop,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
            }
        }

        let observed = Arc::new(Mutex::new(String::new()));
        let store = Store::open_in_memory().unwrap();
        let engine = AgentEngine::new(
            store,
            Arc::new(ToolRegistry::with_builtin_tools()),
            Arc::new(BatchWorkspaceCaller {
                new_ws: new_ws_str,
                calls: std::sync::atomic::AtomicUsize::new(0),
                observed_tool_output: Arc::clone(&observed),
            }),
        );
        let ctx = ToolContext::new(dir_old.path());
        let res = engine
            .run(
                &ctx,
                "switch and read",
                AgentRunConfig {
                    session_id: Some("sess-batch-ws".into()),
                    resume: false,
                    route: ModelRouteConfig {
                        connection_id: "openai".into(),
                        protocol: ModelProtocol::OpenAiChat,
                        endpoint: "http://127.0.0.1:9".into(),
                        api_key: "k".into(),
                        model: "gpt-4o".into(),
                        context_window: 128_000,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(1_024),
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: ModelCapabilities::default(),
                    },
                    frozen_system_blocks: vec![],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 4,
                    force_tool_set: ForceToolSet::Auto,
                    stream: false,
                    json_schema: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(res.final_text, "switched and read");
        let read_out = observed.lock().unwrap().clone();
        assert!(
            read_out.contains("NEW_WS"),
            "subsequent read_file in same batch must read from new workspace, got: {read_out}"
        );
        assert!(
            !read_out.contains("OLD_WS"),
            "subsequent read_file must not read from old workspace: {read_out}"
        );
    }

    #[test]
    fn reactive_image_fallback_strips_media_and_retries_when_provider_rejects_vision() {
        use std::sync::atomic::AtomicUsize;

        struct VisionRejectThenOkCaller {
            calls: AtomicUsize,
            saw_image_first: AtomicBool,
            saw_omission_second: AtomicBool,
        }

        impl ModelCaller for VisionRejectThenOkCaller {
            fn call(
                &self,
                _route: &ModelRouteConfig,
                req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                let n = self.calls.fetch_add(1, Ordering::SeqCst);
                let has_img = request_has_image_media(req);
                if n == 0 {
                    self.saw_image_first.store(has_img, Ordering::SeqCst);
                    return Err(LlmError::Status {
                        status: 400,
                        body: "model 'custom-text-only' does not support image_url inputs".into(),
                    });
                }
                assert!(
                    !has_img,
                    "retry request after image rejection must strip image media"
                );
                let has_note = req.history.iter().any(|m| match m {
                    HistoryMessage::User { content, .. } => content.contains("Media omitted"),
                    _ => false,
                });
                self.saw_omission_second.store(has_note, Ordering::SeqCst);
                Ok(NormalizedModelResponse {
                    response_id: Some("r_ok".into()),
                    response_model: Some("custom-text-only".into()),
                    content: "fallback succeeded".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let caller = Arc::new(VisionRejectThenOkCaller {
            calls: AtomicUsize::new(0),
            saw_image_first: AtomicBool::new(false),
            saw_omission_second: AtomicBool::new(false),
        });
        let engine = AgentEngine::new(
            store,
            Arc::new(ToolRegistry::with_builtin_tools()),
            caller.clone(),
        );
        let ctx = ToolContext::new(dir.path());
        let png_att = MediaAttachment {
            mime_type: "image/png".into(),
            filename: "score.png".into(),
            bytes_base64: "iVBORw0KGgo=".into(),
            raw_bytes_len: 8,
            sha256: "testsha256".into(),
        };
        let res = engine
            .run_with_media(
                &ctx,
                "inspect this image",
                vec![png_att],
                AgentRunConfig {
                    session_id: Some("sess-vision-fallback".into()),
                    resume: false,
                    route: ModelRouteConfig {
                        connection_id: "custom".into(),
                        protocol: ModelProtocol::OpenAiChat,
                        endpoint: "http://127.0.0.1:9".into(),
                        api_key: "k".into(),
                        model: "custom-text-only".into(),
                        context_window: 128_000,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(1_024),
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: ModelCapabilities::default(), // undeclared -> optimistic image_input=true
                    },
                    frozen_system_blocks: vec![],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 4,
                    force_tool_set: ForceToolSet::Auto,
                    stream: false,
                    json_schema: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(res.final_text, "fallback succeeded");
        assert!(caller.saw_image_first.load(Ordering::SeqCst));
        assert!(caller.saw_omission_second.load(Ordering::SeqCst));
        assert_eq!(caller.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn compaction_summary_bidirectional_sampling_preserves_head_goal_and_latest_tail_progress() {
        let mut slice = vec![HistoryMessage::User {
            content: "ORIGINAL_GOAL_MARKER: migrate billing service to Rust".into(),
            media: vec![],
        }];
        for i in 0..40 {
            slice.push(HistoryMessage::Assistant {
                content: format!("Middle step {i}: {}", "filler ".repeat(160)),
                reasoning: None,
                tool_calls: vec![],
                continuation: None,
            });
        }
        slice.push(HistoryMessage::Assistant {
            content: "LATEST_CRITICAL_DISCOVERY: webhook HMAC bug fixed in src/billing.rs".into(),
            reasoning: None,
            tool_calls: vec![],
            continuation: None,
        });

        let req = build_compaction_summary_request(&slice, false, 1024);
        let HistoryMessage::User { content, .. } = &req.history[0] else {
            panic!("expected user summary prompt");
        };
        assert!(
            content.contains("ORIGINAL_GOAL_MARKER"),
            "head original goal must be preserved"
        );
        assert!(
            content.contains("LATEST_CRITICAL_DISCOVERY"),
            "tail latest critical progress must NEVER be truncated away"
        );
        assert!(content.contains("middle messages omitted"));
    }

    #[test]
    fn context_aware_cjk_auto_recall_respects_supersedes_privacy_and_pre_compaction_flush() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let now = now_ms();

        // Superseded old memory
        store
            .upsert_memory(&MemoryItem {
                id: "m-old".into(),
                namespace: "default".into(),
                title: "部署方式".into(),
                content: "以前部署用手工 SSH。".into(),
                tags: vec![],
                created_at_ms: now - 10_000,
                updated_at_ms: now - 10_000,
            })
            .unwrap();
        store
            .put_module_record(
                "memory_meta",
                "m-old",
                &json!({"superseded_by": "m-new", "sensitivity": "normal"}),
            )
            .unwrap();

        // Active Chinese preference
        store
            .upsert_memory(&MemoryItem {
                id: "m-new".into(),
                namespace: "default".into(),
                title: "部署方式偏好".into(),
                content: "生产部署统一使用 Docker Compose 和蓝绿发布。".into(),
                tags: vec!["部署".into()],
                created_at_ms: now,
                updated_at_ms: now,
            })
            .unwrap();

        // Sensitive memory that MUST NOT be recalled on external cloud routes
        store
            .upsert_memory(&MemoryItem {
                id: "m-secret".into(),
                namespace: "default".into(),
                title: "部署密钥提示".into(),
                content: "生产部署内部跳板机密钥路径。".into(),
                tags: vec!["部署".into()],
                created_at_ms: now,
                updated_at_ms: now,
            })
            .unwrap();
        store
            .put_module_record(
                "memory_meta",
                "m-secret",
                &json!({"sensitivity": "sensitive", "importance": 1.0}),
            )
            .unwrap();

        // Context-aware query on anaphoric "继续" picks up prior turn topic "部署方案"
        let history = vec![
            HistoryMessage::User {
                content: "帮我检查一下生产部署方案".into(),
                media: vec![],
            },
            HistoryMessage::User {
                content: "继续".into(),
                media: vec![],
            },
        ];
        let q = extract_context_aware_recall_query("继续", &history);
        let hits = recall_scoped_memories(&store, &q, dir.path(), "sess-cjk", 5, 800, true);
        assert_eq!(hits.len(), 1, "expected only active non-sensitive Chinese memory: {hits:?}");
        assert_eq!(hits[0].id, "m-new");

        // Pre-compaction flush persists user directives before Tier-2 folds them
        let ws_ns = workspace_memory_namespace(dir.path());
        flush_durable_memories_before_fold(
            &store,
            &ws_ns,
            "sess-cjk",
            &[HistoryMessage::User {
                content: "记住：以后所有数据库迁移脚本必须提供回滚方案。".into(),
                media: vec![],
            }],
        );
        let flushed_hits =
            recall_scoped_memories(&store, "数据库迁移回滚方案", dir.path(), "sess-cjk", 5, 800, true);
        assert!(
            flushed_hits.iter().any(|m| m.content.contains("回滚方案")),
            "pre-compaction flush must persist durable directive into SQLite: {flushed_hits:?}"
        );
    }

    #[test]
    fn context_window_defaults_to_256k_and_halves_dynamically_on_overflow() {
        struct HalvingOverflowCaller {
            seen_windows: Mutex<Vec<usize>>,
        }
        impl ModelCaller for HalvingOverflowCaller {
            fn call(
                &self,
                route: &ModelRouteConfig,
                req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                let is_summarizer = req
                    .frozen_system_prefix
                    .iter()
                    .any(|b| b.id == "compaction_summarizer");
                if !is_summarizer {
                    self.seen_windows.lock().unwrap().push(route.context_window);
                }
                // Simulate a model whose true window is ~64K while undeclared (0 -> 256K default):
                // Generic overflow error without explicit number must halve 262_144 -> 131_072 -> 65_536.
                if route.context_window > 65_536 {
                    return Err(LlmError::Status {
                        status: 400,
                        body: r#"{"error":{"code":"context_length_exceeded","message":"Prompt is too long for this model."}}"#.into(),
                    });
                }
                Ok(NormalizedModelResponse {
                    response_id: None,
                    response_model: None,
                    content: if is_summarizer {
                        "Concise compacted summary".into()
                    } else {
                        "recovered after dynamic halving".into()
                    },
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let sid = "sess-dynamic-halve";
        let big = "context_payload_token_".repeat(120);
        let initial_history: Vec<HistoryMessage> = (0..18)
            .flat_map(|i| {
                [
                    HistoryMessage::User {
                        content: format!("User turn {i}: {big}"),
                        media: vec![],
                    },
                    HistoryMessage::Assistant {
                        content: format!("Assistant turn {i}: {big}"),
                        reasoning: None,
                        tool_calls: vec![],
                        continuation: None,
                    },
                ]
            })
            .collect();
        store
            .set_kv(
                &format!("session_state:{sid}"),
                &serde_json::to_value(PersistedSessionState {
                    history: initial_history,
                    policy: EffectivePolicy::default(),
                    activated_tools: vec![],
                    usage: TokenUsage::default(),
                    revision: 1,
                    token_calibration: 1.0,
                    effective_context_window: None,
                    effective_context_model: None,
                })
                .unwrap(),
            )
            .unwrap();
        store
            .upsert_session(&Session {
                id: sid.into(),
                title: "Dynamic Halve Test".into(),
                workspace_root: dir.path().display().to_string(),
                model_connection: None,
                model_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();

        let caller = Arc::new(HalvingOverflowCaller {
            seen_windows: Mutex::new(Vec::new()),
        });
        let tools = Arc::new(ToolRegistry::with_builtin_tools());
        let engine = AgentEngine::new(store.clone(), tools, caller.clone());
        let ctx = ToolContext::new(dir.path());
        let make_cfg = || AgentRunConfig {
            session_id: Some(sid.into()),
            resume: true,
            route: ModelRouteConfig {
                connection_id: "mock".into(),
                protocol: ModelProtocol::OpenAiChat,
                endpoint: "http://127.0.0.1:1/v1".into(),
                api_key: String::new(),
                model: "undeclared-window-model".into(),
                // Undeclared context window (0) must resolve to Core default 256K (262_144)
                context_window: 0,
                compact_threshold_tokens: None,
                max_output_tokens: Some(4096),
                temperature: None,
                top_p: None,
                top_k: None,
                reasoning_effort: None,
                prompt_cache_key: None,
                capabilities: ModelCapabilities::default(),
            },
            frozen_system_blocks: vec![],
            host_capabilities: HostCapabilities::default(),
            policy: EffectivePolicy {
                profile: PermissionProfile::AllowAll,
                workspace_trusted: true,
                network_allowed: true,
                rules: vec![],
                plan_mode: false,
            },
            hooks: HookRunner::default(),
            approval: None,
            max_steps: 2,
            force_tool_set: ForceToolSet::Auto,
            stream: false,
            json_schema: None,
            cancel: Arc::new(AtomicBool::new(false)),
            auto_recall_memory: false,
            inbox: None,
        };

        let res = engine.run(&ctx, "Continue work", make_cfg(), |_| {}).unwrap();
        assert_eq!(res.final_text, "recovered after dynamic halving");
        let windows_turn1 = caller.seen_windows.lock().unwrap().clone();
        assert_eq!(
            windows_turn1,
            vec![262_144, 131_072, 65_536],
            "undeclared window must start at 256K and dynamically halve on overflow: {windows_turn1:?}"
        );

        let saved: PersistedSessionState =
            serde_json::from_value(store.get_kv(&format!("session_state:{sid}")).unwrap().unwrap())
                .unwrap();
        assert_eq!(saved.effective_context_window, Some(65_536));
        assert_eq!(
            saved.effective_context_model.as_deref(),
            Some("undeclared-window-model")
        );

        // Next resumed turn on the same model must start directly at the learned 65_536 window
        // without triggering repeated 256K -> 128K overflows!
        caller.seen_windows.lock().unwrap().clear();
        let res2 = engine.run(&ctx, "Next turn", make_cfg(), |_| {}).unwrap();
        assert_eq!(res2.final_text, "recovered after dynamic halving");
        assert_eq!(
            *caller.seen_windows.lock().unwrap(),
            vec![65_536],
            "resumed session must reuse learned halved context window"
        );
    }

    #[test]
    fn context_window_converges_directly_when_overflow_error_reports_exact_limit() {
        struct ExactLimitOverflowCaller {
            seen_windows: Mutex<Vec<usize>>,
        }
        impl ModelCaller for ExactLimitOverflowCaller {
            fn call(
                &self,
                route: &ModelRouteConfig,
                req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                let is_summarizer = req
                    .frozen_system_prefix
                    .iter()
                    .any(|b| b.id == "compaction_summarizer");
                if !is_summarizer {
                    self.seen_windows.lock().unwrap().push(route.context_window);
                }
                if route.context_window > 65_536 {
                    return Err(LlmError::Status {
                        status: 400,
                        body: r#"{"error":{"code":"context_length_exceeded","message":"This model's maximum context length is 65536 tokens."}}"#.into(),
                    });
                }
                Ok(NormalizedModelResponse {
                    response_id: None,
                    response_model: None,
                    content: if is_summarizer {
                        "Compact summary".into()
                    } else {
                        "converged directly".into()
                    },
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let sid = "sess-exact-limit";
        let big = "exact_limit_payload_".repeat(120);
        let initial_history: Vec<HistoryMessage> = (0..12)
            .flat_map(|i| {
                [
                    HistoryMessage::User {
                        content: format!("User {i}: {big}"),
                        media: vec![],
                    },
                    HistoryMessage::Assistant {
                        content: format!("Assistant {i}: {big}"),
                        reasoning: None,
                        tool_calls: vec![],
                        continuation: None,
                    },
                ]
            })
            .collect();
        store
            .set_kv(
                &format!("session_state:{sid}"),
                &serde_json::to_value(PersistedSessionState {
                    history: initial_history,
                    policy: EffectivePolicy::default(),
                    activated_tools: vec![],
                    usage: TokenUsage::default(),
                    revision: 1,
                    token_calibration: 1.0,
                    effective_context_window: None,
                    effective_context_model: None,
                })
                .unwrap(),
            )
            .unwrap();
        store
            .upsert_session(&Session {
                id: sid.into(),
                title: "Exact Limit".into(),
                workspace_root: dir.path().display().to_string(),
                model_connection: None,
                model_id: None,
                created_at_ms: 1,
                updated_at_ms: 1,
            })
            .unwrap();

        let caller = Arc::new(ExactLimitOverflowCaller {
            seen_windows: Mutex::new(Vec::new()),
        });
        let engine = AgentEngine::new(
            store.clone(),
            Arc::new(ToolRegistry::with_builtin_tools()),
            caller.clone(),
        );
        let res = engine
            .run(
                &ToolContext::new(dir.path()),
                "Continue",
                AgentRunConfig {
                    session_id: Some(sid.into()),
                    resume: true,
                    route: ModelRouteConfig {
                        connection_id: "mock".into(),
                        protocol: ModelProtocol::OpenAiChat,
                        endpoint: "http://127.0.0.1:1/v1".into(),
                        api_key: String::new(),
                        model: "exact-limit-model".into(),
                        context_window: 0,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(4096),
                        temperature: None,
                        top_p: None,
                        top_k: None,
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: ModelCapabilities::default(),
                    },
                    frozen_system_blocks: vec![],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 2,
                    force_tool_set: ForceToolSet::Auto,
                    stream: false,
                    json_schema: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(res.final_text, "converged directly");
        assert_eq!(
            *caller.seen_windows.lock().unwrap(),
            vec![262_144, 65_536],
            "must jump directly from 262_144 to reported 65_536 in one step"
        );
    }

    #[test]
    fn reactive_sampling_fallback_strips_params_and_retries_when_provider_rejects_temperature() {
        struct SamplingRejectingCaller {
            seen: Mutex<Vec<(Option<f64>, Option<f64>, Option<u32>, bool)>>,
        }
        impl ModelCaller for SamplingRejectingCaller {
            fn call(
                &self,
                route: &ModelRouteConfig,
                _req: &StructuredModelRequest,
                _stream: bool,
                _on_delta: &mut dyn FnMut(ModelStreamDelta),
            ) -> Result<NormalizedModelResponse, LlmError> {
                self.seen.lock().unwrap().push((
                    route.temperature,
                    route.top_p,
                    route.top_k,
                    route.capabilities.sampling_parameters,
                ));
                if route.capabilities.sampling_parameters && route.temperature.is_some() {
                    return Err(LlmError::Status {
                        status: 400,
                        body: r#"{"error":{"type":"invalid_request_error","message":"Unsupported parameter: 'temperature' is not supported with this model."}}"#.into(),
                    });
                }
                Ok(NormalizedModelResponse {
                    response_id: None,
                    response_model: None,
                    content: "sampling stripped ok".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                })
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let caller = Arc::new(SamplingRejectingCaller {
            seen: Mutex::new(Vec::new()),
        });
        let engine = AgentEngine::new(
            store,
            Arc::new(ToolRegistry::with_builtin_tools()),
            caller.clone(),
        );
        let mut caps = ModelCapabilities::default();
        caps.sampling_parameters = true;
        let res = engine
            .run(
                &ToolContext::new(dir.path()),
                "Hello",
                AgentRunConfig {
                    session_id: None,
                    resume: false,
                    route: ModelRouteConfig {
                        connection_id: "mock".into(),
                        protocol: ModelProtocol::OpenAiResponses,
                        endpoint: "http://127.0.0.1:1/v1".into(),
                        api_key: String::new(),
                        model: "reasoning-model".into(),
                        context_window: 262_144,
                        compact_threshold_tokens: None,
                        max_output_tokens: Some(4096),
                        temperature: Some(0.3),
                        top_p: Some(0.9),
                        top_k: Some(40),
                        reasoning_effort: None,
                        prompt_cache_key: None,
                        capabilities: caps,
                    },
                    frozen_system_blocks: vec![],
                    host_capabilities: HostCapabilities::default(),
                    policy: EffectivePolicy {
                        profile: PermissionProfile::AllowAll,
                        workspace_trusted: true,
                        network_allowed: true,
                        rules: vec![],
                        plan_mode: false,
                    },
                    hooks: HookRunner::default(),
                    approval: None,
                    max_steps: 2,
                    force_tool_set: ForceToolSet::Auto,
                    stream: false,
                    json_schema: None,
                    cancel: Arc::new(AtomicBool::new(false)),
                    auto_recall_memory: false,
                    inbox: None,
                },
                |_| {},
            )
            .unwrap();
        assert_eq!(res.final_text, "sampling stripped ok");
        assert_eq!(
            *caller.seen.lock().unwrap(),
            vec![
                (Some(0.3), Some(0.9), Some(40), true),
                (None, None, None, false),
            ]
        );
    }
}
