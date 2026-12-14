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
const MAX_CONSECUTIVE_MALFORMED_TOOL_CALLS: usize = 3;
const MAX_ACTIVE_TOOL_MEDIA_ATTACHMENTS: usize = 24;
const TOOL_MEDIA_EVICTION_HIGH_WATERMARK: usize = 32;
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
        Ok(Self::from_client(LlmClient::new(timeout_secs)?))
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
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<&'a str>,
    #[serde(serialize_with = "serialize_session_history")]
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

// These bounded device reads are scoped to the live turn. In particular, never
// issue a tool_output handle that can outlive a conversation's source grant.
fn private_device_read(name: &str) -> bool {
    matches!(
        name,
        "device_read_health"
            | "device_search_contacts"
            | "device_search_reminders"
            | "device_search_calendar_events"
            | "data_source_query"
    )
}

/// Keep the tool-call pair valid on resume without replaying private device data.
/// The current turn still sees the complete result in its in-memory history.
fn serialize_session_history<S: serde::Serializer>(
    history: &[HistoryMessage],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut seq = serializer.serialize_seq(Some(history.len()))?;
    for message in history {
        match message {
            HistoryMessage::Tool {
                call_id,
                tool_name,
                is_error,
                ..
            } if private_device_read(tool_name) => {
                seq.serialize_element(&HistoryMessage::Tool {
                    call_id: call_id.clone(),
                    tool_name: tool_name.clone(),
                    payload: ToolModelPayload::text("private_result_not_retained"),
                    is_error: *is_error,
                    media: Vec::new(),
                })?;
            }
            _ => seq.serialize_element(message)?,
        }
    }
    seq.end()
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

fn build_route_budget(
    route: &ModelRouteConfig,
    window: usize,
    auto_compact_percent: Option<u8>,
) -> ContextBudget {
    ContextBudget::for_window(window, route.capabilities.reasoning)
        .with_explicit_output_limit(route.max_output_tokens)
        .with_auto_compact_percent(auto_compact_percent)
        .with_explicit_compact_threshold(route.compact_threshold_tokens)
}

fn calibrate_budget(budget: ContextBudget, calibration: f64) -> ContextBudget {
    ContextBudget {
        context_window_tokens: ((budget.context_window_tokens as f64) / calibration)
            .round()
            .max(MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS as f64) as usize,
        explicit_compact_threshold_tokens: budget
            .explicit_compact_threshold_tokens
            .map(|t| ((t as f64) / calibration).round().max(1_024.0) as usize),
        ..budget
    }
}

fn resolve_learned_window(
    saved_window: Option<usize>,
    saved_model: Option<&str>,
    route_model: &str,
    configured: usize,
) -> Option<usize> {
    saved_window
        .filter(|&w| w >= MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS && w < configured)
        .filter(|_| saved_model.is_none_or(|m| m == route_model))
}

fn apply_live_workspace_switch(
    run_ctx: &mut ToolContext,
    live_workspace: &RwLock<PathBuf>,
    active_policy: &mut EffectivePolicy,
    middleware: &ToolExecutionMiddleware,
    store: &Store,
    session_id: &str,
    new_ws: &str,
) -> bool {
    let new_path = PathBuf::from(new_ws);
    if !new_path.is_dir() {
        return false;
    }
    if run_ctx.workspace_root != new_path {
        run_ctx.workspace_root = new_path.clone();
        if let Ok(mut ws) = live_workspace.write() {
            *ws = new_path;
        }
        active_policy.apply_durable_grants(store, session_id, &run_ctx.workspace_root);
        middleware.update_policy(active_policy.clone());
    }
    true
}

fn err_outcome(code: &str, msg: &str) -> MiddlewareOutcome {
    MiddlewareOutcome {
        result: ToolExecutionResult::err_structured(code, msg, None),
        reminders: Vec::new(),
    }
}

struct SessionStatePersister {
    run_id: Option<String>,
    session_id: String,
    key: String,
    revision: u64,
}

/// The streaming journal can advance more often than the engine checkpoint.
/// Reconcile only the current run's prose, preserving tool pairs and metadata.
pub fn recover_interrupted_history(
    tx: &nola_store::StoreTx<'_>,
    session_id: &str,
    run_id: &str,
    text: &str,
    reasoning: &str,
) -> Result<(), nola_store::StoreError> {
    let key = format!("session_state:{session_id}");
    let Some(mut state) = tx.get_kv(&key)? else {
        return Ok(());
    };
    if state["run_id"] != run_id || (text.is_empty() && reasoning.is_empty()) {
        return Ok(());
    }
    let Some(revision) = state["revision"].as_u64().and_then(|v| v.checked_add(1)) else {
        return Ok(());
    };
    let Some(history) = state["history"].as_array_mut() else {
        return Ok(());
    };
    match history.last().and_then(|message| message["role"].as_str()) {
        Some("user" | "tool") => history.push(json!({"role": "assistant", "content": ""})),
        Some("assistant") => {}
        _ => return Ok(()),
    }
    let Some(last) = history.last_mut() else {
        return Ok(());
    };
    if last["tool_calls"].as_array().is_some_and(|calls| !calls.is_empty())
        || !last["continuation"].is_null()
    {
        return Ok(());
    }
    for (field, recovered) in [("content", text), ("reasoning", reasoning)] {
        let saved = last[field].as_str().unwrap_or_default();
        if recovered.len() > saved.len() && recovered.starts_with(saved) {
            last[field] = json!(recovered);
        }
    }
    state["revision"] = json!(revision);
    tx.set_kv(&key, &state)
}

impl SessionStatePersister {
    fn save(
        &mut self,
        store: &Store,
        history: &[HistoryMessage],
        policy: &EffectivePolicy,
        activated_tools: &[String],
        usage: &TokenUsage,
        token_calibration: f64,
        effective_context_window: Option<usize>,
        model: &str,
    ) -> Result<(), AgentError> {
        let next_revision = self.revision.saturating_add(1);
        let val = serde_json::to_value(PersistedSessionStateRef {
            run_id: self.run_id.as_deref(),
            history,
            policy,
            activated_tools,
            usage,
            revision: next_revision,
            token_calibration: token_calibration.clamp(1.0, 2.5),
            effective_context_window,
            effective_context_model: effective_context_window.map(|_| model),
        })
        .unwrap_or(json!({}));
        if !store.set_kv_cas_json_revision(&self.key, &val, Some(self.revision))? {
            return Err(AgentError::ConcurrentSessionConflict {
                session_id: self.session_id.clone(),
                reason: format!(
                    "stored state at '{}' advanced past expected revision {}",
                    self.key, self.revision
                ),
            });
        }
        self.revision = next_revision;
        Ok(())
    }

    fn save_with_partial(
        &mut self,
        store: &Store,
        history: &mut Vec<HistoryMessage>,
        text: &str,
        reasoning: &str,
        policy: &EffectivePolicy,
        activated_tools: &[String],
        usage: &TokenUsage,
        token_calibration: f64,
        effective_context_window: Option<usize>,
        model: &str,
    ) -> Result<(), AgentError> {
        let has_partial = !text.is_empty() || !reasoning.is_empty();
        if has_partial {
            history.push(HistoryMessage::Assistant {
                content: text.to_owned(),
                reasoning: (!reasoning.is_empty()).then(|| reasoning.to_owned()),
                tool_calls: Vec::new(),
                continuation: None,
            });
        }
        let res = self.save(
            store,
            history,
            policy,
            activated_tools,
            usage,
            token_calibration,
            effective_context_window,
            model,
        );
        if has_partial {
            history.pop();
        }
        res
    }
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
        let marker = json!({
            "conversation_id": session_id,
            "before_messages": 0,
            "after_messages": 0,
            "summary": summary,
        });
        let _ = store.append_event(
            session_id,
            "compaction_marker",
            marker.clone(),
            DEFAULT_MAX_EVENTS_PER_SCOPE,
        );
        let mut resp = marker;
        resp.as_object_mut().unwrap().insert("ok".into(), json!(true));
        return Ok(resp);
    };

    let mut state: PersistedSessionState = serde_json::from_value(raw_state)
        .map_err(|e| format!("invalid persisted session state for '{session_id}': {e}"))?;
    let before_messages = state.history.len();
    let budget = match route {
        Some(r) => {
            let configured =
                resolve_context_window((r.context_window >= 512).then_some(r.context_window));
            let effective = resolve_learned_window(
                state.effective_context_window,
                state.effective_context_model.as_deref(),
                &r.model,
                configured,
            )
            .unwrap_or(configured);
            build_route_budget(r, effective, store.get_auto_compact_percent())
        }
        None => ContextBudget::for_window(
            state
                .effective_context_window
                .filter(|&w| w >= MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS)
                .unwrap_or(DEFAULT_CONTEXT_WINDOW_TOKENS),
            false,
        )
        .with_auto_compact_percent(store.get_auto_compact_percent()),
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
    if !store
        .set_kv_cas_json_revision(&state_key, &persisted, Some(expected_rev))
        .map_err(|e| e.to_string())?
    {
        return Err(format!(
            "concurrent session update conflict while compacting '{session_id}' (expected revision {expected_rev})"
        ));
    }
    let marker = json!({
        "conversation_id": session_id,
        "before_messages": before_messages,
        "after_messages": after_messages,
        "tokens_before": report.tokens_before,
        "tokens_after": report.tokens_after,
        "summary": summary,
    });
    let _ = store.append_event(
        session_id,
        "compaction_marker",
        marker.clone(),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );
    let mut resp = marker;
    resp.as_object_mut().unwrap().insert("ok".into(), json!(true));
    Ok(resp)
}

pub type SourceDeliveryCheck = fn(&Store, &str, &str, bool) -> Result<bool, StoreError>;

pub struct AgentEngine {
    check_source: Option<SourceDeliveryCheck>,
    atif: Option<Arc<crate::atif::AtifRecorder>>,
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
            atif: None,
        }
    }

    pub fn with_source_delivery_check(mut self, check: SourceDeliveryCheck) -> Self {
        self.check_source = Some(check);
        self
    }

    pub fn with_atif_recorder(mut self, recorder: Arc<crate::atif::AtifRecorder>) -> Self {
        self.atif = Some(recorder);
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
                run_id,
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
        run_id: Option<&str>,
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
                        if let Some(saved_window) = resolve_learned_window(
                            saved.effective_context_window,
                            saved.effective_context_model.as_deref(),
                            &cfg.route.model,
                            configured_context_window,
                        ) {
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
        if let Some(ref atif) = self.atif {
            if !atif.is_subagent() {
                atif.set_session_id(&session_id);
                atif.record_user_step(user_prompt);
            }
        }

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
        let store_auto_compact_percent = self.store.get_auto_compact_percent();
        let mut budget = build_route_budget(&cfg.route, effective_context_window, store_auto_compact_percent);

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
        let mut consecutive_malformed_tool_calls = 0usize;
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
        let sid_hash = &sha256_hex(session_id.as_bytes())[..16];
        match active_route
            .prompt_cache_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(base_key) => {
                if !base_key.ends_with(sid_hash) {
                    let prefix: String = base_key.chars().take(47).collect();
                    active_route.prompt_cache_key = Some(format!("{prefix}:{sid_hash}"));
                }
            }
            None => {
                active_route.prompt_cache_key = Some(format!("nola:{sid_hash}"));
            }
        }
        let mut persister = SessionStatePersister {
            run_id: run_id.map(str::to_owned),
            session_id: session_id.clone(),
            key: state_key,
            revision: state_revision,
        };
        // A process can exit while the provider is still preparing its first token.
        persister.save(
            &self.store,
            &history,
            &active_policy,
            catalog.active_names(),
            &session_usage,
            token_calibration,
            learned_context_window,
            &active_route.model,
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
            let mut calibrated_budget = calibrate_budget(budget, token_calibration);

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

            // Three-tier compaction:
            // - Tier-1 (lossless micro-compaction) triggers early at `micro_compact_threshold()` (75%)
            //   when it reclaims >= 10% of history tokens, keeping sessions out of high-context drift.
            // - Tier-2 (working-state summary) + Tier-3 (hard limit) fire at `auto_compact_threshold()` (default 85%).
            // Guarded by `CompactionLoopBreaker` (`consecutive_compactions >= 3` without >= 15% reduction
            // blocks further automatic compaction for this turn).
            if !compaction_breaker.is_blocked() {
                let micro_trigger = calibrated_budget
                    .history_budget(raw_overhead, calibrated_budget.micro_compact_threshold());
                let summary_trigger = calibrated_budget
                    .history_budget(raw_overhead, calibrated_budget.auto_compact_threshold());
                let pre_tokens = crate::compaction::estimate_history_tokens(&history);
                if pre_tokens > micro_trigger {
                    let comp = compact_history_with_flush(
                        &mut history,
                        calibrated_budget,
                        raw_overhead,
                        &llm_summarizer,
                        Some(&pre_compaction_flush),
                        false,
                    );
                    if pre_tokens > summary_trigger || comp.saved_tokens() > 0 {
                        compaction_breaker.record_attempt(comp.tokens_before, comp.tokens_after);
                    }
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
                        if let Some(ref atif) = self.atif {
                            atif.record_system_step(
                                &format!(
                                    "[Nola compaction] {} -> {} tokens (micro_tools={}, summary_messages={})",
                                    comp.tokens_before,
                                    comp.tokens_after,
                                    comp.micro_compacted_tools,
                                    comp.summary_compacted_messages
                                ),
                                Some(json!({
                                    "tokens_before": comp.tokens_before,
                                    "tokens_after": comp.tokens_after,
                                    "micro_tools": comp.micro_compacted_tools,
                                    "summary_messages": comp.summary_compacted_messages
                                })),
                            );
                        }
                    }
                }
            }

            // Event-driven background shell job completion notifications (0 KV prefix drift!)
            let completed_jobs = run_ctx.shell.drain_completed_notices(&session_id);
            if !completed_jobs.is_empty() {
                let summary = completed_jobs
                    .iter()
                    .map(|n| {
                        let tail = if !n.stderr_tail.trim().is_empty() && n.exit_code != 0 {
                            n.stderr_tail.trim()
                        } else {
                            n.stdout_tail.trim()
                        };
                        let clipped: String = tail.chars().rev().take(400).collect::<String>().chars().rev().collect();
                        if clipped.is_empty() {
                            format!("- {} exited with status {} ({}ms): {}", n.job_id, n.exit_code, n.duration_ms, n.command)
                        } else {
                            format!("- {} exited with status {} ({}ms): {}\n  tail: {}", n.job_id, n.exit_code, n.duration_ms, n.command, clipped)
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                pending_reminders.push(RuntimeReminder {
                    tag: "background_job_completed".into(),
                    text: format!("Background shell job(s) finished:\n{summary}"),
                });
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
            let calibrated_est_input =
                ((estimated_req_tokens as f64) * token_calibration).ceil() as usize;
            request.max_output_tokens = budget.clamp_output_limit_for_input(calibrated_est_input);

            let stream_reset_flag = Arc::new(AtomicBool::new(false));
            let physical_check = Arc::clone(&restrict);

            let mut step_streamed_text = false;
            let mut step_streamed_trailing_newlines = 0;
            let mut overflow_halvings: usize = 0;
            let mut retried_output_clamp = false;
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
                        persister.save_with_partial(
                            &self.store,
                            history,
                            text,
                            reasoning,
                            &active_policy,
                            catalog.active_names(),
                            &session_usage,
                            token_calibration,
                            learned_context_window,
                            &active_route.model,
                        )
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
                        let overflow_error_raw: Option<&str> = match &error {
                            LlmError::Status { body, .. } => Some(body.as_str()),
                            LlmError::Wire(msg) => Some(msg.as_str()),
                            _ => None,
                        };
                        let reported_ctx = overflow_error_raw
                            .and_then(nola_types::extract_context_limit_from_overflow_error);
                        let reported_prompt = overflow_error_raw
                            .and_then(nola_types::extract_prompt_tokens_from_overflow_error);

                        // Fast path for strict `prompt + max_tokens > context_window` refusals:
                        // clamp `max_output_tokens` to fit the server-reported remaining room
                        // without halving `effective_context_window` or discarding history!
                        if !retried_output_clamp {
                            let target_window = reported_ctx
                                .map(|w| w.min(effective_context_window))
                                .unwrap_or(effective_context_window);
                            let prompt_est = reported_prompt.unwrap_or(calibrated_est_input);
                            let safe_room = target_window
                                .saturating_sub(prompt_est)
                                .saturating_sub(256);
                            if safe_room >= 1_024 && safe_room < request.max_output_tokens {
                                if let Some(w) = reported_ctx.filter(|&w| w < effective_context_window) {
                                    effective_context_window = w;
                                    learned_context_window = Some(w);
                                    active_route.context_window = w;
                                    budget = build_route_budget(
                                        &active_route,
                                        w,
                                        self.store.get_auto_compact_percent(),
                                    );
                                    calibrated_budget = calibrate_budget(budget, token_calibration);
                                }
                                request.max_output_tokens = safe_room;
                                retried_output_clamp = true;
                                if last_checkpoint.is_some() {
                                    on_event(AgentEvent::StreamReset);
                                }
                                step_streamed_text = false;
                                step_streamed_trailing_newlines = 0;
                                continue;
                            }
                        }

                        let mut total_tokens_before: Option<usize> = None;
                        let mut last_tokens_after: usize = 0;
                        let mut total_micro_tools: usize = 0;
                        let mut total_summary_messages: usize = 0;
                        let mut made_progress = false;
                        let mut overflow_error_hint = overflow_error_raw;

                        while overflow_halvings < MAX_DYNAMIC_OVERFLOW_HALVINGS {
                            let prev_window = effective_context_window;
                            // If the server explicitly confirmed the real window equals our current
                            // `effective_context_window`, keep the true window on the first compaction
                            // pass instead of permanently halving a 262K model down to 131K!
                            let server_confirmed_same_window = overflow_halvings == 0
                                && reported_ctx.is_some_and(|w| w >= prev_window);
                            effective_context_window = if server_confirmed_same_window {
                                overflow_error_hint.take();
                                prev_window
                            } else {
                                match overflow_error_hint.take() {
                                    Some(hint) => next_context_window_on_overflow(prev_window, Some(hint)),
                                    None => halve_context_window_on_overflow(prev_window),
                                }
                            };
                            overflow_halvings += 1;
                            if effective_context_window < prev_window {
                                learned_context_window = Some(effective_context_window);
                            }
                            active_route.context_window = effective_context_window;
                            budget = build_route_budget(&active_route, effective_context_window, self.store.get_auto_compact_percent());
                            calibrated_budget = calibrate_budget(budget, token_calibration);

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
                            persister.save_with_partial(
                                &self.store,
                                &mut history,
                                &partial_text,
                                &partial_reasoning,
                                &active_policy,
                                catalog.active_names(),
                                &session_usage,
                                token_calibration,
                                learned_context_window,
                                &active_route.model,
                            )?;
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
                                if let Some(ref atif) = self.atif {
                                    atif.record_system_step(
                                        &format!(
                                            "[Nola compaction] {} -> {} tokens (micro_tools={}, summary_messages={})",
                                            before,
                                            last_tokens_after,
                                            total_micro_tools,
                                            total_summary_messages
                                        ),
                                        Some(json!({
                                            "tokens_before": before,
                                            "tokens_after": last_tokens_after,
                                            "micro_tools": total_micro_tools,
                                            "summary_messages": total_summary_messages,
                                            "reason": "context_overflow_recovery"
                                        })),
                                    );
                                }
                            }
                        }
                        token_calibration = (token_calibration * 1.25).clamp(1.0, 2.5);
                        persister.save(
                            &self.store,
                            &history,
                            &active_policy,
                            catalog.active_names(),
                            &session_usage,
                            token_calibration,
                            learned_context_window,
                            &active_route.model,
                        )?;
                        request.history = history.clone();
                        let post_est = ((estimate_request_tokens(&request) as f64)
                            * token_calibration)
                            .ceil() as usize;
                        request.max_output_tokens = budget.clamp_output_limit_for_input(post_est);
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
                        checkpoint(&mut history, "", "")?;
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

            let atif_step_idx = self.atif.as_ref().map(|atif| {
                let extra = (resp.stop_reason == ModelStopReason::OutputLimit)
                    .then(|| json!({ "stop_reason": "output_limit" }));
                atif.record_agent_step(
                    &active_route.model,
                    nola_llm::normalized_wire_reasoning_effort(
                        active_route.reasoning_effort.as_deref(),
                    ),
                    &resp.content,
                    resp.reasoning.as_deref(),
                    &resp.tool_calls,
                    &step_usage,
                    active_route.protocol,
                    extra,
                )
            });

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
                let reached_limit = consecutive_output_limits >= MAX_CONSECUTIVE_OUTPUT_LIMITS;
                if reached_limit {
                    final_text = if cfg.json_schema.is_some() {
                        resp.content
                    } else {
                        join_assistant_segments(&accumulated_text_segments)
                    };
                } else {
                    pending_reminders.push(RuntimeReminder {
                        tag: "output_limit".into(),
                        text: "Your previous response reached max_output_tokens and was truncated. Any partial tool call was safely discarded. Continue cleanly using smaller, focused edits.".into(),
                    });
                }
                persister.save(
                    &self.store,
                    &history,
                    &active_policy,
                    catalog.active_names(),
                    &session_usage,
                    token_calibration,
                    learned_context_window,
                    &active_route.model,
                )?;
                if reached_limit {
                    break;
                }
                continue;
            }
            consecutive_output_limits = 0;

            // Final assistant response (no tool calls)
            if resp.tool_calls.is_empty() {
                // Guard against reasoning-only empty turns: nudge to continue!
                if resp.content.trim().is_empty() {
                    consecutive_empty_responses += 1;
                    if consecutive_empty_responses <= MAX_CONSECUTIVE_EMPTY_RESPONSES {
                        if matches!(
                            history.last(),
                            Some(HistoryMessage::Assistant { content, tool_calls, .. })
                                if content.trim().is_empty() && tool_calls.is_empty()
                        ) {
                            history.pop();
                        }
                        pending_reminders.push(RuntimeReminder {
                            tag: "empty_response".into(),
                            text: "Your previous turn produced only internal reasoning with empty visible output and no tool calls. Continue directly by invoking the next tool call or providing your final answer.".into(),
                        });
                        persister.save(
                            &self.store,
                            &history,
                            &active_policy,
                            catalog.active_names(),
                            &session_usage,
                            token_calibration,
                            learned_context_window,
                            &active_route.model,
                        )?;
                        continue;
                    }
                }
                // Guard against malformed/leaked raw tool-call XML or control tokens
                // (e.g. Qwen `<tool_call>=read_file>...</tool_call>`) that the server failed to
                // parse into structured `tool_calls`: discard the leaked turn and nudge to retry
                // instead of terminating the agent loop mid-task.
                if cfg.json_schema.is_none()
                    && !catalog.active_names().is_empty()
                    && looks_like_leaked_tool_call_markup(&resp.content)
                {
                    consecutive_malformed_tool_calls += 1;
                    if consecutive_malformed_tool_calls <= MAX_CONSECUTIVE_MALFORMED_TOOL_CALLS {
                        if accumulated_text_segments
                            .last()
                            .is_some_and(|seg| seg == &resp.content)
                        {
                            accumulated_text_segments.pop();
                        }
                        if matches!(
                            history.last(),
                            Some(HistoryMessage::Assistant { content, tool_calls, .. })
                                if tool_calls.is_empty() && content == &resp.content
                        ) {
                            history.pop();
                        }
                        if step_streamed_text {
                            on_event(AgentEvent::StreamReset);
                        }
                        pending_reminders.push(RuntimeReminder {
                            tag: "malformed_tool_call".into(),
                            text: "Your previous response emitted raw or malformed tool-call markup in plain text instead of a structured tool call, so no tool was executed. Retry by invoking the tool properly via the structured tool-calling interface (or provide your final answer without raw tool-call tags).".into(),
                        });
                        persister.save(
                            &self.store,
                            &history,
                            &active_policy,
                            catalog.active_names(),
                            &session_usage,
                            token_calibration,
                            learned_context_window,
                            &active_route.model,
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
                persister.save(
                    &self.store,
                    &history,
                    &active_policy,
                    catalog.active_names(),
                    &session_usage,
                    token_calibration,
                    learned_context_window,
                    &active_route.model,
                )?;
                break;
            }
            consecutive_empty_responses = 0;
            consecutive_malformed_tool_calls = 0;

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

            // Skill batch hygiene: `skill_load` MUST be invoked alone first.
            let mixed_skill_batch = resp.tool_calls.iter().any(|tc| tc.name == "skill_load")
                && resp.tool_calls.iter().any(|tc| tc.name != "skill_load");

            // Execute tool batch: read-only batches (including read-only git actions) run in parallel!
            let all_read_only = !mixed_skill_batch
                && resp.tool_calls.len() > 1
                && resp.tool_calls.iter().all(|tc| match tc.name.as_str() {
                    "set_workspace" => false,
                    "git" => matches!(
                        tc.arguments.get("action").and_then(Value::as_str).unwrap_or(""),
                        "status" | "diff" | "log" | "show" | "blame" | "worktree_list"
                    ),
                    name => self.registry.get(name).is_some_and(|h| h.spec().read_only),
                });

            let outcomes: Vec<MiddlewareOutcome> = if mixed_skill_batch {
                resp.tool_calls
                    .iter()
                    .map(|_| {
                        err_outcome(
                            "mixed_skill_load_batch",
                            "skill_load cannot be mixed with other tools in the same batch; invoke skill_load alone first so you can read and follow its instructions before running other tools.",
                        )
                    })
                    .collect()
            } else if all_read_only {
                let mut collected = Vec::with_capacity(resp.tool_calls.len());
                for chunk in resp.tool_calls.chunks(MAX_PARALLEL_READ_TOOLS) {
                    if cfg.cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        collected.extend(chunk.iter().map(|_| err_outcome("cancelled", "execution cancelled")));
                        continue;
                    }
                    let (mw, run_ctx_ref) = (&middleware, &run_ctx);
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
                                h.join().unwrap_or_else(|_| {
                                    err_outcome("tool_panic", "parallel read-only tool thread panicked")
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
                    if cfg.cancel.load(Ordering::Relaxed) {
                        cancelled = true;
                        collected.push(err_outcome("cancelled", "execution cancelled"));
                        continue;
                    }
                    let outcome =
                        middleware.execute(&self.registry, &run_ctx, &tc.name, tc.arguments.clone());
                    if tc.name == "set_workspace" && !outcome.result.is_error {
                        if let Some(new_ws) = outcome
                            .result
                            .payload
                            .to_model_value()
                            .get("workspace_root")
                            .and_then(Value::as_str)
                        {
                            apply_live_workspace_switch(
                                &mut run_ctx,
                                &live_workspace,
                                &mut active_policy,
                                &middleware,
                                &self.store,
                                &session_id,
                                new_ws,
                            );
                        }
                    }
                    collected.push(outcome);
                }
                collected
            };

            let mut guard_batch = Vec::with_capacity(resp.tool_calls.len());
            for (tc, out) in resp.tool_calls.iter().zip(outcomes) {
                if tc.name == "tool_search" && !out.result.is_error {
                    let val = out.result.payload.to_model_value();
                    if let Some(arr) = val.get("activate_names").and_then(Value::as_array) {
                        let names: Vec<String> = arr
                            .iter()
                            .filter_map(Value::as_str)
                            .take(8)
                            .map(ToString::to_string)
                            .collect();
                        catalog.activate_tail(&names, &self.registry);
                    }
                }
                if tc.name == "skill_load" && !out.result.is_error {
                    let val = out.result.payload.to_model_value();
                    if val.get("body").and_then(Value::as_str).is_some() {
                        let skill_name = val.get("name").and_then(Value::as_str).unwrap_or("skill");
                        pending_reminders.push(RuntimeReminder {
                            tag: format!("skill:{skill_name}"),
                            text: format!(
                                "Follow the loaded '{skill_name}' skill instructions from the tool result above."
                            ),
                        });
                    }
                }
                if tc.name == "set_workspace" && !out.result.is_error {
                    let val = out.result.payload.to_model_value();
                    if let Some(new_ws) = val.get("workspace_root").and_then(Value::as_str) {
                        if apply_live_workspace_switch(
                            &mut run_ctx,
                            &live_workspace,
                            &mut active_policy,
                            &middleware,
                            &self.store,
                            &session_id,
                            new_ws,
                        ) {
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
                let effective_payload = if tc.name != "tool_output"
                    && !private_device_read(&tc.name)
                {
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
                if let (Some(ref atif), Some(step_idx)) = (&self.atif, atif_step_idx) {
                    let referenced_task_id = if matches!(
                        tc.name.as_str(),
                        "spawn_agent" | "delegate_expert" | "task_control"
                    ) {
                        effective_payload
                            .to_model_value()
                            .get("task_id")
                            .and_then(Value::as_str)
                            .map(ToString::to_string)
                    } else {
                        None
                    };
                    atif.record_tool_observation(
                        step_idx,
                        &tc.call_id,
                        if private_device_read(&tc.name) {
                            "private_result_not_retained".to_string()
                        } else {
                            effective_payload.to_model_string()
                        },
                        out.result.is_error,
                        referenced_task_id.as_deref(),
                    );
                }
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

            // Retain up to TOOL_MEDIA_EVICTION_HIGH_WATERMARK active tool media attachments
            // before batch-evicting down to MAX_ACTIVE_TOOL_MEDIA_ATTACHMENTS. This keeps
            // multi-view vision sessions (CAD drawings, sheet music, multi-page screenshots)
            // intact without LRU thrashing or per-turn KV-cache prefix invalidation.
            let total_tool_media: usize = history
                .iter()
                .map(|m| match m {
                    HistoryMessage::Tool { media, .. } => media.len(),
                    _ => 0,
                })
                .sum();
            if total_tool_media > TOOL_MEDIA_EVICTION_HIGH_WATERMARK {
                evict_stale_tool_media(&mut history, MAX_ACTIVE_TOOL_MEDIA_ATTACHMENTS);
            }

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
                    persister.save(
                        &self.store,
                        &history,
                        &active_policy,
                        catalog.active_names(),
                        &session_usage,
                        token_calibration,
                        learned_context_window,
                        &active_route.model,
                    )?;
                    break;
                }
            }

            persister.save(
                &self.store,
                &history,
                &active_policy,
                catalog.active_names(),
                &session_usage,
                token_calibration,
                learned_context_window,
                &active_route.model,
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
    let mut candidate_map: std::collections::HashMap<String, (MemoryItem, f64)> =
        std::collections::HashMap::new();
    if let Ok(scored) = store.search_memory_scored(query, Some(&namespaces), fetch_cap) {
        for (item, rel) in scored {
            candidate_map.insert(item.id.clone(), (item, rel));
        }
    }
    if let Ok(rrf_hits) = store.hybrid_search_memories_rrf(Some(&namespaces), query, None, fetch_cap) {
        for (item, rrf_score) in rrf_hits {
            // Normalize RRF score (~0.015..0.04) into [0.22, 0.90] so strong semantic hits
            // pass the relevance threshold even when lexical tokens differ.
            let semantic_rel = (rrf_score * 22.0).clamp(0.22, 0.90);
            candidate_map
                .entry(item.id.clone())
                .and_modify(|e| {
                    if semantic_rel > e.1 {
                        e.1 = (e.1 + semantic_rel * 0.35).min(1.0);
                    }
                })
                .or_insert((item, semantic_rel));
        }
    }
    if candidate_map.is_empty() {
        return Vec::new();
    }
    let candidates: Vec<(MemoryItem, f64)> = candidate_map.into_values().collect();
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
        // Never recall superseded/tombstoned or bi-temporally expired memories!
        if meta_val
            .get("superseded_by")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty())
            || meta_val
                .get("valid_until_ms")
                .and_then(|v| v.as_i64())
                .is_some_and(|ts| ts > 0 && ts <= now)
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

fn summarize_history_with(
    route: &ModelRouteConfig,
    slice: &[HistoryMessage],
    limit: usize,
    cancel: Option<Arc<AtomicBool>>,
    mut invoke: impl FnMut(&ModelRouteConfig, &StructuredModelRequest, &CallParams) -> Option<NormalizedModelResponse>,
) -> Option<String> {
    if slice.is_empty() {
        return None;
    }
    let summary_route = compaction_summary_route(route);
    for concise_retry in [false, true] {
        let req = build_compaction_summary_request(slice, concise_retry, limit);
        let params = compaction_summary_call_params(cancel.clone());
        let resp = invoke(&summary_route, &req, &params)?;
        if let Some(summary) = accept_compaction_summary(&resp) {
            return Some(summary);
        }
    }
    None
}

fn summarize_history_with_caller(
    caller: &dyn ModelCaller,
    route: &ModelRouteConfig,
    slice: &[HistoryMessage],
    limit: usize,
    cancel: Option<Arc<AtomicBool>>,
) -> Option<String> {
    summarize_history_with(route, slice, limit, cancel, |r, req, params| {
        caller.call_cancellable(r, req, params, false, &mut |_| {}).ok()
    })
}

fn summarize_history_with_llm_client(
    client: &LlmClient,
    route: &ModelRouteConfig,
    slice: &[HistoryMessage],
    limit: usize,
) -> Option<String> {
    if route.model.trim().is_empty() || route.endpoint.trim().is_empty() {
        return None;
    }
    summarize_history_with(route, slice, limit, None, |r, req, params| {
        client
            .complete_with_call_params(r, req, params, false, &mut |_| {})
            .ok()
    })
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
            let partition_anthropic = |items: Vec<Value>, insert_text: Option<&str>| {
                let (mut thinking, other): (Vec<Value>, Vec<Value>) = items.into_iter().partition(|b| {
                    matches!(
                        b.get("type").and_then(Value::as_str),
                        Some("thinking" | "redacted_thinking")
                    )
                });
                if let Some(txt) = insert_text {
                    thinking.push(serde_json::json!({ "type": "text", "text": txt }));
                }
                thinking.extend(other);
                thinking
            };
            *prev_continuation = match (prev_continuation.take(), continuation) {
                (Some(mut prev_c), Some(next_c))
                    if prev_c.protocol == next_c.protocol && prev_c.model == next_c.model =>
                {
                    prev_c.items.extend(next_c.items);
                    if prev_c.protocol == nola_types::ModelProtocol::AnthropicMessages {
                        prev_c.items = partition_anthropic(prev_c.items, None);
                    }
                    if next_c.response_id.is_some() {
                        prev_c.response_id = next_c.response_id;
                    }
                    Some(prev_c)
                }
                (None, Some(mut next_c))
                    if next_c.protocol == nola_types::ModelProtocol::AnthropicMessages =>
                {
                    next_c.items = partition_anthropic(next_c.items, Some(&prev_text_snapshot));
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

/// Remove fenced markdown code blocks (` ``` ... ``` `) and inline code spans (`` `...` ``)
/// so discussions/examples of XML or tool-call syntax never trigger malformed-tool-call recovery.
fn strip_markdown_code(text: &str) -> String {
    let mut no_fences = String::with_capacity(text.len());
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            no_fences.push_str(line);
            no_fences.push('\n');
        }
    }
    let mut out = String::with_capacity(no_fences.len());
    let mut in_inline = false;
    for ch in no_fences.chars() {
        if ch == '`' {
            in_inline = !in_inline;
            continue;
        }
        if !in_inline {
            out.push(ch);
        }
    }
    out
}

/// Detect when a model emitted raw/malformed tool-call markup directly into plain text
/// (e.g. `<tool_call>=read_file>\n<parameter=path>...</parameter>\n</function>\n</tool_call>`)
/// with no parsed structured `tool_calls`.
fn looks_like_leaked_tool_call_markup(content: &str) -> bool {
    let stripped = strip_markdown_code(content);
    let trimmed = stripped.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();

    // Unmistakable raw tool-call wrapper or special control tokens outside code fences/spans.
    if lower.contains("<tool_call>")
        || lower.contains("<tool_call=")
        || lower.contains("<tool_call ")
        || lower.contains("</tool_call>")
        || lower.contains("<|tool_call")
        || lower.contains("<|tool_calls_section")
        || lower.contains("<|call:")
        || (lower.contains("<function_calls>") && lower.contains("</function_calls>"))
    {
        return true;
    }

    // Qwen / XML-style function/parameter blocks emitted without a `<tool_call>` wrapper.
    if (lower.contains("<function=") && lower.contains("</function>"))
        || (lower.contains("<parameter=") && lower.contains("</parameter>"))
        || (lower.contains("<invoke ") && lower.contains("</invoke>"))
    {
        return true;
    }

    false
}

#[cfg(test)]
mod malformed_tool_call_tests {
    use super::looks_like_leaked_tool_call_markup;

    #[test]
    fn detects_qwen_malformed_tool_call_xml_and_special_tokens() {
        // Exact real-world failure observed on Qwen4 NVFP4 during DeepSWE bandit task:
        let bandit_leak = "<tool_call>=read_file>\n<parameter=path>\n/app/bandit/formatters/utils.py\n</parameter>\n</function>\n</tool_call>";
        assert!(looks_like_leaked_tool_call_markup(bandit_leak));

        let prose_then_leak = "Let me check that file first.\n<tool_call>\n{\"name\": \"read_file\", \"arguments\": {\"path\": \"/app/a.py\"}}\n</tool_call>";
        assert!(looks_like_leaked_tool_call_markup(prose_then_leak));

        let raw_fn_xml = "<function=bash>\n<parameter=command>pytest -q</parameter>\n</function>";
        assert!(looks_like_leaked_tool_call_markup(raw_fn_xml));

        let special_tok = "<|tool_call_begin|>read_file{\"path\":\"foo.rs\"}";
        assert!(looks_like_leaked_tool_call_markup(special_tok));
    }

    #[test]
    fn ignores_normal_prose_and_markdown_code_examples() {
        assert!(!looks_like_leaked_tool_call_markup(
            "Done! All 88 tests pass and the working tree is clean."
        ));
        assert!(!looks_like_leaked_tool_call_markup(
            "Here is an example of the XML format:\n```xml\n<tool_call>\n<function=read_file><parameter=path>a</parameter></function>\n</tool_call>\n```\nLet me know if you need anything else."
        ));
        assert!(!looks_like_leaked_tool_call_markup(
            "The server failed to parse `<tool_call>` and `</tool_call>` tags when the prefix was malformed."
        ));
        assert!(!looks_like_leaked_tool_call_markup(
            "The HTML template renders <div>hello</div> and <span>world</span>."
        ));
    }
}
