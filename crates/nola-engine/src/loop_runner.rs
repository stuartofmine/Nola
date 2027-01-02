// SPDX-License-Identifier: AGPL-3.0-only
//! Core Agent Loop Runner: immutable `frozen_system_prefix`, prefix-stable tool catalog,
//! parallel read-only tool batches, `nola-store` session/event persistence, `OutputLimit`
//! continuation, cancellation, and `--json-schema` validation.

use crate::attachment_history::SavedDocument;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};

use nola_llm::{CallParams, LlmClient, LlmError, RetryNotice};
use nola_store::{extract_bilingual_terms, Store, StoreError, DEFAULT_MAX_EVENTS_PER_SCOPE};
use nola_tools::{CodeModeDispatcher, ToolContext, ToolRegistry};
use nola_tools::turn_activity::{Activity, TurnActivities};
use nola_types::{
    estimate_request_tokens, estimate_text_tokens, halve_context_window_on_overflow,
    is_context_overflow_message, new_id, next_context_window_on_overflow, now_ms,
    resolve_context_window, sha256_hex, ContentVersion, ContextBudget, FrozenSystemBlock,
    GenerationParams, HistoryMessage, HookDecision, HookEvent, HostCapabilities, MediaAttachment,
    ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta, NormalizedModelResponse,
    ResourceEffect, ResourceOperation, RuntimeReminder, Session, StructuredModelRequest, TokenUsage,
    ToolExecutionResult, ToolModelPayload, VersionTransition, DEFAULT_CONTEXT_WINDOW_TOKENS,
    MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use thiserror::Error;

use crate::catalog::{ForceToolSet, ToolCatalog};
use crate::compaction::{
    compact_history_budgeted, compact_history_force, compact_history_with_flush,
    head_tail_truncate, CompactionLoopBreaker,
};
use crate::bot_context::{BotContextResolver, BotPrompt};
use crate::hooks::HookRunner;
use crate::loop_guard::{LoopGuard, LoopGuardVerdict};
use crate::middleware::{ApprovalCallback, MiddlewareOutcome, ToolExecutionMiddleware};
use crate::planning::is_plan_mode;
use crate::policy::EffectivePolicy;
use crate::resume::{reminder, settled, Resume};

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

pub const UNREADABLE_CHAT: &str = "Nola couldn't load the saved context for this chat. Start a new chat to continue.";

impl AgentError {
    pub fn user_friendly_message(&self) -> String {
        match self {
            AgentError::Llm(e) => e.user_friendly_message(),
            AgentError::Store(e) => format!("Storage error: {e}"),
            AgentError::CorruptedSessionState { .. } => UNREADABLE_CHAT.into(),
            AgentError::ConcurrentSessionConflict { .. } =>
                "This conversation was changed from another window at the same time. Reload it and try again.".into(),
            AgentError::SchemaValidation(msg) => format!("Output schema validation failed: {msg}"),
            AgentError::Cancelled => "Turn cancelled.".to_string(),
        }
    }
}

impl From<&AgentError> for nola_types::CanonicalError {
    fn from(err: &AgentError) -> Self {
        use nola_types::{CanonicalError, ErrorCategory, RecoveryAction};
        match err {
            AgentError::Llm(e) => CanonicalError::from(e),
            AgentError::Store(e) => CanonicalError::from(e),
            AgentError::CorruptedSessionState { session_id, reason } => CanonicalError::new("corrupted_session_state", ErrorCategory::Storage, err.user_friendly_message())
                .with_recovery_action(RecoveryAction::RefreshState)
                .with_debug_detail(format!("session_id={session_id}: {reason}"))
                .with_metadata("session_id", json!(session_id)),
            AgentError::ConcurrentSessionConflict { session_id, reason } => CanonicalError::new("revision_conflict", ErrorCategory::Conflict, err.user_friendly_message())
                .with_recovery_action(RecoveryAction::RefreshState)
                .with_debug_detail(format!("session_id={session_id}: {reason}"))
                .with_metadata("session_id", json!(session_id)),
            AgentError::SchemaValidation(msg) => CanonicalError::new("schema_validation_failed", ErrorCategory::Validation, err.user_friendly_message())
                .with_recovery_action(RecoveryAction::EditAndRetry).with_debug_detail(msg.clone()),
            AgentError::Cancelled => CanonicalError::new("cancelled", ErrorCategory::Cancelled, err.user_friendly_message())
                .with_recovery_action(RecoveryAction::None),
        }
    }
}

impl From<AgentError> for nola_types::CanonicalError {
    fn from(err: AgentError) -> Self { Self::from(&err) }
}

pub trait ModelCaller: Send + Sync {
    fn expert_route(&self, _store: &Store, parent: &ModelRouteConfig, selection: &str) -> Result<ModelRouteConfig, String> {
        let mut route = parent.clone();
        route.model = selection.to_owned();
        Ok(route)
    }
    fn discloses_externally(&self, _route: &ModelRouteConfig) -> bool { true }
    /// Runs before every request. A task can take longer than a sign-in token is valid.
    fn renew_credentials(&self, _store: &Store, _route: &mut ModelRouteConfig) {}
    fn call(&self, route: &ModelRouteConfig, req: &StructuredModelRequest, stream: bool, on_delta: &mut dyn FnMut(ModelStreamDelta)) -> Result<NormalizedModelResponse, LlmError>;
    fn call_cancellable(&self, route: &ModelRouteConfig, req: &StructuredModelRequest, call_params: &CallParams, stream: bool, on_delta: &mut dyn FnMut(ModelStreamDelta)) -> Result<NormalizedModelResponse, LlmError> {
        if call_params.cancel.as_ref().is_some_and(|f| f.load(Ordering::Relaxed)) { return Err(LlmError::Cancelled); }
        self.call(route, req, stream, on_delta)
    }
}

pub type ExpertRouteResolver = fn(&Store, &ModelRouteConfig, &str) -> Result<ModelRouteConfig, String>;
pub type FallbackResolver = Arc<dyn Fn(&ModelRouteConfig) -> Vec<ModelRouteConfig> + Send + Sync>;

pub struct HttpModelCaller {
    expert_resolver: Option<ExpertRouteResolver>,
    client: LlmClient,
    verified_local: Option<fn(&ModelRouteConfig) -> bool>,
    fallbacks: Option<FallbackResolver>,
    renew: Option<fn(&Store, &mut ModelRouteConfig)>,
    generation: GenerationParams,
    on_retry: Option<Arc<dyn Fn(RetryNotice) + Send + Sync>>,
}

impl HttpModelCaller {
    pub fn new(timeout_secs: u64) -> Result<Self, LlmError> { Ok(Self::from_client(LlmClient::new(timeout_secs)?)) }
    pub fn from_client(client: LlmClient) -> Self {
        Self { client, verified_local: None, expert_resolver: None, fallbacks: None, renew: None, generation: GenerationParams::default(), on_retry: None }
    }
    pub fn with_expert_route_resolver(mut self, resolver: ExpertRouteResolver) -> Self { self.expert_resolver = Some(resolver); self }
    pub fn with_local_runtime_verifier(mut self, verify: fn(&ModelRouteConfig) -> bool) -> Self { self.verified_local = Some(verify); self }
    pub fn with_credentials(mut self, renew: fn(&Store, &mut ModelRouteConfig)) -> Self { self.renew = Some(renew); self }
    pub fn with_fallbacks(mut self, fallbacks: Option<FallbackResolver>) -> Self { self.fallbacks = fallbacks; self }
    fn fallback_routes(&self, route: &ModelRouteConfig) -> Vec<ModelRouteConfig> { self.fallbacks.as_ref().map(|r| r(route)).unwrap_or_default() }
    pub fn with_generation(mut self, generation: GenerationParams) -> Self { self.generation = generation; self }
    pub fn with_retry_notice<F: Fn(RetryNotice) + Send + Sync + 'static>(mut self, on_retry: F) -> Self { self.on_retry = Some(Arc::new(on_retry)); self }
    pub fn client(&self) -> &LlmClient { &self.client }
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
        !(local(route) && self.fallback_routes(route).iter().all(local))
    }
    fn renew_credentials(&self, store: &Store, route: &mut ModelRouteConfig) {
        if let Some(renew) = self.renew { renew(store, route); }
    }
    fn call(&self, route: &ModelRouteConfig, req: &StructuredModelRequest, stream: bool, on_delta: &mut dyn FnMut(ModelStreamDelta)) -> Result<NormalizedModelResponse, LlmError> {
        let params = CallParams { generation: self.generation.clone(), fallbacks: self.fallback_routes(route), on_retry: self.on_retry.clone(), ..Default::default() };
        self.client.complete_with_call_params(route, req, &params, stream, on_delta)
    }
    fn call_cancellable(&self, route: &ModelRouteConfig, req: &StructuredModelRequest, call_params: &CallParams, stream: bool, on_delta: &mut dyn FnMut(ModelStreamDelta)) -> Result<NormalizedModelResponse, LlmError> {
        let mut eff = call_params.clone();
        if eff.fallbacks.is_empty() { eff.fallbacks = self.fallback_routes(route); }
        if eff.generation == GenerationParams::default() && self.generation != GenerationParams::default() { eff.generation = self.generation.clone(); }
        if eff.on_retry.is_none() && self.on_retry.is_some() { eff.on_retry = self.on_retry.clone(); }
        self.client.complete_with_call_params(route, req, &eff, stream, on_delta)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AgentEvent {
    SessionStarted { session_id: String, model: String },
    TextDelta { delta: String },
    ReasoningDelta { delta: String },
    StreamReset,
    /// An agent lost its model and tries again. Nola's own retries go to `ModelCaller::on_retry`.
    ModelRetry(RetryNotice),
    /// Progress from an agent that runs its own tools, see `ModelStreamDelta`.
    HostedToolStarted { name: String },
    ToolStarted { call_id: String, name: String, arguments: Value },
    ToolFinished {
        call_id: String, name: String, is_error: bool, summary: String, effects: Vec<ResourceEffect>,
        /// Additive v2 discriminator. Old readers still see an unsuccessful call.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cancelled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        full_output_ref: Option<String>,
    },
    Compacted { tokens_before: usize, tokens_after: usize, micro_tools: usize, summary_messages: usize },
    TurnCompleted {
        session_id: String, steps: usize, usage: TokenUsage, final_text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cancelled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
    },
}

pub struct AgentRunConfig {
    pub session_id: Option<String>,
    pub resume: bool,
    pub route: ModelRouteConfig,
    pub frozen_system_blocks: Vec<FrozenSystemBlock>,
    pub host_capabilities: HostCapabilities,
    pub policy: EffectivePolicy,
    pub hooks: HookRunner,
    pub approval: Option<ApprovalCallback>,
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
        for eff in effects.iter().filter(|e| e.transition.changed()) {
            self.mutation_seq += 1;
            let version = match &eff.transition {
                VersionTransition::Created { after } | VersionTransition::Modified { after, .. } => Some(after.clone()),
                VersionTransition::Deleted { before } => Some(before.clone()),
                VersionTransition::Unchanged { version } => Some(version.clone()),
                VersionTransition::Unobservable { .. } => None,
            };
            self.last_mutation_seq.insert(eff.uri.clone(), self.mutation_seq);
            self.modified.insert(eff.uri.clone(), ModifiedFileRecord {
                uri: eff.uri.clone(), operation: eff.operation.clone(), version,
                last_modified_step: step, verified_after_edit: false,
            });
        }
    }

    fn record_tool_outcome(&mut self, step: usize, tool_name: &str, args: &Value, result: &ToolExecutionResult) {
        self.record_effects(step, &result.effects);
        let is_check = matches!(tool_name, "bash" | "pty_exec" | "lsp_diagnostics")
            || (tool_name == "git" && matches!(args.get("action").and_then(Value::as_str).unwrap_or(""), "status" | "diff"));
        if is_check && !self.modified.is_empty() {
            let passed = !result.is_error;
            self.mutation_seq += 1;
            if passed { self.last_passing_check_seq = Some(self.mutation_seq); }
            self.checks.push(VerificationCheckRecord {
                step, tool_name: tool_name.to_string(),
                summary: result.payload.ui_summary().chars().take(180).collect(), passed,
            });
        }
    }

    fn finalize(&self) -> Option<VerificationSummary> {
        if self.modified.is_empty() && self.checks.is_empty() { return None; }
        let mut files: Vec<ModifiedFileRecord> = self.modified.values().cloned().map(|mut rec| {
            rec.verified_after_edit = rec.operation == ResourceOperation::Delete || {
                let mod_seq = self.last_mutation_seq.get(&rec.uri).copied().unwrap_or(0);
                self.last_passing_check_seq.is_some_and(|chk| chk > mod_seq)
            };
            rec
        }).collect();
        files.sort_by(|a, b| a.uri.cmp(&b.uri));
        let all_modified_verified = files.iter().all(|f| f.verified_after_edit);
        Some(VerificationSummary { modified_files: files, verification_checks: self.checks.clone(), all_modified_verified })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentRunResult {
    pub session_id: String,
    pub final_text: String,
    pub steps: usize,
    pub usage: TokenUsage,
    pub effects: Vec<ResourceEffect>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_media: Vec<MediaAttachment>,
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verification: Option<VerificationSummary>,
}

fn default_token_calibration() -> f64 { 1.0 }

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedSessionState {
    // Keep additive v2 fields from another writer across replies and compaction.
    // They are opaque storage, never model input or authority.
    #[serde(flatten)]
    extensions: serde_json::Map<String, Value>,
    #[serde(default)]
    accounting: SessionAccounting,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    attachment_documents: Vec<SavedDocument>,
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
    /// The configured window this limit was learned under. A limit without one,
    /// or learned under another setting, says nothing about the current setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effective_context_configured: Option<usize>,
}

impl PersistedSessionState {
    fn learned_window(&self, route: &ModelRouteConfig) -> Option<usize> {
        resolve_learned_window(
            self.effective_context_window, self.effective_context_model.as_deref(),
            self.effective_context_configured, &route.model, configured_window(route),
        )
    }
}

/// A side exchange has no tool activations, credentials or grant history.
/// The first normal turn applies its own freshly resolved policy.
pub fn promoted_exchange_state(question: &str, answer: &str) -> Result<Value, serde_json::Error> {
    serde_json::to_value(PersistedSessionState {
        history: vec![
            HistoryMessage::User { content: question.to_owned(), media: Vec::new() },
            HistoryMessage::Assistant {
                content: answer.to_owned(), reasoning: None, tool_calls: Vec::new(), continuation: None,
            },
        ],
        token_calibration: default_token_calibration(),
        ..Default::default()
    })
}

// Early v2 promotions saved only the two messages. Require both the marker
// and the exact shape written by that producer. A normal damaged session
// must still fail closed. Reading this seed never rewrites the database.
fn is_promoted_seed(store: &Store, session_id: &str, raw: &Value) -> bool {
    if !raw.as_object().is_some_and(|obj| obj.len() == 1) { return false; }
    let Some([user, assistant]) = raw["history"].as_array().map(Vec::as_slice) else { return false };
    let (Some(question), Some(answer)) = (user["content"].as_str(), assistant["content"].as_str()) else { return false };
    !question.is_empty() && !answer.is_empty()
        && *user == json!({"role":"user","content":question,"media":[]})
        && *assistant == json!({"role":"assistant","content":answer,"reasoning":null,"tool_calls":[]})
        && matches!(store.get_kv(&format!("conv_meta:{session_id}")), Ok(Some(meta))
            if meta["promoted_from_side_question"] == true && meta["promoted_from_conversation_id"].is_string())
}

fn normalize_session_state(
    store: &Store, session_id: &str, mut raw: Value,
) -> Result<(Value, bool), serde_json::Error> {
    let Some(obj) = raw.as_object() else {
        return Err(serde::de::Error::custom("expected a saved session object"));
    };
    let incomplete = !["history", "policy", "activated_tools"].iter().all(|key| obj.contains_key(*key));
    let recovered = incomplete && (obj.contains_key("usage") || is_promoted_seed(store, session_id, &raw));
    if recovered {
        if !obj.contains_key("history") { raw["history"] = json!([]); }
        if raw.get("policy").is_none() { raw["policy"] = serde_json::to_value(EffectivePolicy::default())?; }
        if raw.get("activated_tools").is_none() { raw["activated_tools"] = json!([]); }
    }
    // This checkpoint owner belongs to the previous turn. Only the new
    // persister may set it for interrupted-history recovery.
    if let Some(object) = raw.as_object_mut() { object.remove("run_id"); }
    Ok((raw, recovered))
}

fn deserialize_persisted_session_state(
    store: &Store, session_id: &str, raw: Value,
) -> Result<(PersistedSessionState, bool), serde_json::Error> {
    let (raw, recovered) = normalize_session_state(store, session_id, raw)?;
    serde_json::from_value(raw).map(|state| (state, recovered))
}

fn unreadable_session(session_id: &str, error: serde_json::Error) -> AgentError {
    AgentError::CorruptedSessionState {
        session_id: session_id.into(),
        reason: format!("stored state at 'session_state:{session_id}' failed to deserialize ({error}); refusing to reset or overwrite existing session data"),
    }
}

fn lock_turn(store: &Store, id: &str, cancel: &AtomicBool) -> Result<nola_store::SessionTurnLock, AgentError> {
    nola_store::SessionTurnLock::acquire(store, id, Some(cancel)).map_err(|error| match error {
        StoreError::LockBusy(_) if cancel.load(Ordering::Acquire) => AgentError::Cancelled,
        error => AgentError::Store(error),
    })
}

/// Hold the same per-conversation lock as a normal turn. Validate before sending
/// anything to the external process and preserve fields owned by other writers.
pub struct ExternalSessionTurn<'a> {
    _lock: nola_store::SessionTurnLock,
    store: &'a Store,
    id: &'a str,
    state: Value,
    usage: TokenUsage,
    revision: u64,
}

impl<'a> ExternalSessionTurn<'a> {
    pub fn begin(store: &'a Store, id: &'a str, cancel: &AtomicBool, prompt: &str) -> Result<Self, AgentError> {
        let lock = lock_turn(store, id, cancel)?;
        let (mut state, recovered) = match store.get_kv(&format!("session_state:{id}"))? {
            Some(value) => normalize_session_state(store, id, value).map_err(|e| unreadable_session(id, e))?,
            None => (json!({"history": [], "policy": EffectivePolicy::default(), "activated_tools": []}), false),
        };
        let saved = PersistedSessionState::deserialize(&state).map_err(|e| unreadable_session(id, e))?;
        if recovered && saved.history.is_empty() {
            state["history"] = serde_json::to_value(hydrate_history_from_events(store, id, prompt))
                .map_err(StoreError::Json)?;
        }
        Ok(Self { _lock: lock, store, id, state, usage: saved.usage, revision: saved.revision })
    }

    pub fn finish(mut self, prompt: &str, answer: &str, usage: &TokenUsage) -> Result<(), AgentError> {
        if prompt.trim().is_empty() && answer.trim().is_empty() && usage == &TokenUsage::default() {
            return Ok(());
        }
        let history = self.state.get_mut("history").and_then(Value::as_array_mut)
            .ok_or_else(|| AgentError::CorruptedSessionState {
                session_id: self.id.into(), reason: "Invalid session history".into(),
            })?;
        if !prompt.trim().is_empty() {
            history.push(serde_json::to_value(HistoryMessage::User {
                content: prompt.into(), media: Vec::new(),
            }).map_err(StoreError::Json)?);
        }
        if !answer.trim().is_empty() {
            history.push(serde_json::to_value(HistoryMessage::Assistant {
                content: answer.into(), reasoning: None, tool_calls: Vec::new(), continuation: None,
            }).map_err(StoreError::Json)?);
        }
        self.usage.accumulate(usage);
        self.state["usage"] = serde_json::to_value(self.usage).map_err(StoreError::Json)?;
        self.state["revision"] = json!(self.revision.saturating_add(1));
        save_session_revision(self.store, self.id, &format!("session_state:{}", self.id), &self.state, self.revision)
    }
}

fn save_session_revision(store: &Store, id: &str, key: &str, state: &Value, revision: u64) -> Result<(), AgentError> {
    if !store.set_kv_cas_json_revision(key, state, Some(revision))? {
        if store.conversation_deleted(id)? { return Err(AgentError::Cancelled); }
        return Err(AgentError::ConcurrentSessionConflict {
            session_id: id.into(),
            reason: format!("stored state at '{key}' advanced past expected revision {revision}"),
        });
    }
    Ok(())
}

fn hydrate_history_from_events(store: &Store, session_id: &str, current_user_prompt: &str) -> Vec<HistoryMessage> {
    let latest_seq = store.latest_event_sequence(session_id).unwrap_or(0);
    if latest_seq <= 0 { return Vec::new(); }
    let Ok(events) = store.read_event_range(session_id, latest_seq.saturating_sub(4_000).max(1), 4_000) else { return Vec::new(); };
    let mut history = Vec::new();
    for ev in events {
        let Some(content) = ev.payload.get("content")
            .or_else(|| ev.payload.get("text"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else { continue; };
        match ev.kind.as_str() {
            "chat_user" | "user_message" | "messaging_inbound" => history.push(HistoryMessage::User { content: content.to_string(), media: Vec::new() }),
            "chat_assistant" | "assistant_message" => history.push(HistoryMessage::Assistant { content: content.to_string(), reasoning: None, tool_calls: Vec::new(), continuation: None }),
            _ => {}
        }
    }
    if let Some(HistoryMessage::User { content, .. }) = history.last() {
        if content.trim() == current_user_prompt.trim() { history.pop(); }
    }
    history
}

#[derive(Serialize)]
struct PersistedSessionStateRef<'a> {
    #[serde(flatten)]
    extensions: &'a serde_json::Map<String, Value>,
    #[serde(skip_serializing_if = "<[SavedDocument]>::is_empty")]
    attachment_documents: &'a [SavedDocument],
    #[serde(skip_serializing_if = "Option::is_none")]
    run_id: Option<&'a str>,
    #[serde(serialize_with = "serialize_session_history")]
    history: &'a [HistoryMessage],
    policy: &'a EffectivePolicy,
    activated_tools: &'a [String],
    usage: &'a TokenUsage,
    accounting: &'a SessionAccounting,
    revision: u64,
    token_calibration: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_context_window: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_context_model: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effective_context_configured: Option<usize>,
}

fn private_tool_result(name: &str) -> bool {
    source_result(name) || matches!(name, "conversation_history" | "conversation_recall")
}

fn source_result(name: &str) -> bool {
    nola_types::conversation_access::DeviceRead::named(name).is_some()
        || nola_types::conversation_access::DeviceRead::eventkit_reader(name).is_some()
        || matches!(name, "document_search" | "data_source_manage")
}

/// Preserve tool call IDs while removing revoked content. Called again by
/// the wire adapter for each fallback, with the actual target's trust level.
fn restrict_sources(reg: &ToolRegistry, owner: &str, cloud: bool, req: &mut StructuredModelRequest) {
    req.prefix_stable_tools.retain(|schema| !source_result(&schema.name)
        || reg.get(&schema.name).is_some_and(|tool| tool.source_reader().is_none_or(|reader|
            reader.permits(owner, cloud, None))));
    let mut calls = BTreeMap::new();
    for message in &mut req.history {
        match message {
            HistoryMessage::Assistant { tool_calls, .. } => {
                calls.clear();
                for call in tool_calls.iter().filter(|tc| source_result(&tc.name)) {
                    calls.insert(call.call_id.as_str(), (call.name.as_str(), &call.arguments));
                }
            }
            HistoryMessage::Tool { call_id, tool_name, payload, media, is_error } if source_result(tool_name) && !*is_error => {
                let permitted = match (payload as &ToolModelPayload, calls.remove(call_id.as_str()), reg.get(tool_name)) {
                    (ToolModelPayload::Structured { model_data, .. }, Some((name, args)), Some(tool)) if name == tool_name =>
                        tool.source_reader().is_some_and(|reader| reader.permits(owner, cloud, Some((args, model_data)))),
                    (ToolModelPayload::Text(text), _, _) if text == "private_result_not_retained" => true,
                    _ => false,
                };
                if !permitted {
                    *payload = ToolModelPayload::text("source_unavailable");
                    *is_error = true;
                    media.clear();
                }
            }
            _ => {}
        }
    }
}

fn serialize_session_history<S: serde::Serializer>(history: &[HistoryMessage], serializer: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut seq = serializer.serialize_seq(Some(history.len()))?;
    for message in history {
        match message {
            HistoryMessage::Tool { call_id, tool_name, is_error, .. } if private_tool_result(tool_name) => {
                seq.serialize_element(&HistoryMessage::Tool {
                    call_id: call_id.clone(), tool_name: tool_name.clone(),
                    payload: ToolModelPayload::text("private_result_not_retained"), is_error: *is_error, media: Vec::new(),
                })?;
            }
            _ => seq.serialize_element(message)?,
        }
    }
    seq.end()
}

#[derive(Deserialize)]
struct PersistedSessionUsageOnly { #[serde(default)] usage: TokenUsage }

pub fn workspace_memory_namespace(workspace_root: &Path) -> String {
    let canonical = nola_tools::canonicalize_clean(workspace_root).unwrap_or_else(|_| workspace_root.to_path_buf());
    format!("ws:{}", &sha256_hex(canonical.to_string_lossy().as_bytes())[..16])
}

pub fn load_session_usage(store: &Store, session_id: &str) -> TokenUsage {
    store.get_kv(&format!("session_state:{session_id}")).ok().flatten()
        .and_then(|v| serde_json::from_value::<PersistedSessionUsageOnly>(v).ok())
        .map(|s| s.usage).unwrap_or_default()
}

/// A provider limit found below the configured window, and that window.
#[derive(Clone, Copy)]
struct LearnedWindow { tokens: usize, configured: usize }

fn build_route_budget(route: &ModelRouteConfig, window: usize, auto_compact_percent: Option<u8>) -> ContextBudget {
    ContextBudget::for_window(window, route.capabilities.reasoning)
        .with_explicit_output_limit(route.max_output_tokens)
        .with_auto_compact_percent(auto_compact_percent)
        .with_explicit_compact_threshold(route.compact_threshold_tokens)
}

fn configured_window(route: &ModelRouteConfig) -> usize {
    resolve_context_window((route.context_window >= 512).then_some(route.context_window))
}

/// The one budget for a saved conversation: compaction and every usage display
/// read it, so a changed model setting reaches both at once.
pub fn session_budget(percent: Option<u8>, route: Option<&ModelRouteConfig>, state: &Value) -> ContextBudget {
    let tokens = |key: &str| state[key].as_u64().map(|n| n as usize);
    let saved = tokens("effective_context_window");
    if let Some(r) = route {
        let window = configured_window(r);
        let learned = resolve_learned_window(
            saved, state["effective_context_model"].as_str(), tokens("effective_context_configured"), &r.model, window,
        );
        build_route_budget(r, learned.unwrap_or(window), percent)
    } else {
        let window = saved.filter(|&w| w >= MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS).unwrap_or(DEFAULT_CONTEXT_WINDOW_TOKENS);
        ContextBudget::for_window(window, false).with_auto_compact_percent(percent)
    }
}

fn calibrate_budget(budget: ContextBudget, calibration: f64) -> ContextBudget {
    ContextBudget {
        context_window_tokens: ((budget.context_window_tokens as f64) / calibration).round().max(MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS as f64) as usize,
        explicit_compact_threshold_tokens: budget.explicit_compact_threshold_tokens.map(|t| ((t as f64) / calibration).round().max(1_024.0) as usize),
        ..budget
    }
}

fn resolve_learned_window(
    saved: Option<usize>, saved_model: Option<&str>, learned_under: Option<usize>, route_model: &str, configured: usize,
) -> Option<usize> {
    saved.filter(|&w| w >= MIN_DYNAMIC_CONTEXT_WINDOW_TOKENS && w < configured)
        .filter(|_| learned_under == Some(configured) && saved_model.is_none_or(|m| m == route_model))
}

fn apply_live_workspace_switch(
    run_ctx: &mut ToolContext, live_workspace: &RwLock<PathBuf>, active_policy: &mut EffectivePolicy,
    middleware: &ToolExecutionMiddleware, store: &Store, session_id: &str, new_ws: &str,
) -> bool {
    let new_path = PathBuf::from(new_ws);
    if !new_path.is_dir() { return false; }
    let cur = nola_tools::canonicalize_clean(&run_ctx.workspace_root).unwrap_or_else(|_| run_ctx.workspace_root.clone());
    let target = nola_tools::canonicalize_clean(&new_path).unwrap_or(new_path);
    if cur == target { return false; }
    run_ctx.workspace_root = target.clone();
    if let Ok(mut ws) = live_workspace.write() { *ws = target.clone(); }
    active_policy.apply_durable_grants(store, session_id, &run_ctx.workspace_root);
    middleware.update_policy(active_policy.clone());
    if let Ok(Some(mut sess)) = store.get_session(session_id) {
        sess.workspace_root = target.display().to_string();
        sess.updated_at_ms = now_ms();
        let _ = store.upsert_session(&sess);
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn maybe_handle_workspace_switch(
    tool_name: &str, result: &ToolExecutionResult, run_ctx: &mut ToolContext, live_workspace: &RwLock<PathBuf>,
    active_policy: &mut EffectivePolicy, middleware: &ToolExecutionMiddleware, store: &Store,
    session_id: &str, pending_reminders: &mut Vec<RuntimeReminder>, blocks: &mut Vec<FrozenSystemBlock>,
) {
    if tool_name != "set_workspace" || result.is_error { return; }
    let val = result.payload.to_model_value();
    if val.get("switched").and_then(Value::as_bool) == Some(false) { return; }
    if let Some(new_ws) = val.get("workspace_root").and_then(Value::as_str) {
        if apply_live_workspace_switch(run_ctx, live_workspace, active_policy, middleware, store, session_id, new_ws) {
            crate::project_instructions::refresh(blocks, &run_ctx.workspace_root);
            pending_reminders.push(RuntimeReminder {
                tag: "workspace_switched".into(),
                text: format!("Active conversation workspace is now {new_ws}. Subsequent file, git, and bash tools now operate inside this workspace."),
            });
        }
    }
}

fn execute_admitted_tool(
    registry: &ToolRegistry, middleware: &ToolExecutionMiddleware, ctx: &ToolContext,
    call: &nola_types::ModelToolCall, cancel: &AtomicBool,
) -> MiddlewareOutcome {
    if cancel.load(Ordering::Acquire) {
        return err_outcome("cancelled", "execution cancelled");
    }
    if let Some(reason) = nola_llm::unreadable_arguments_error(&call.arguments) {
        return err_outcome("invalid_arguments", &reason);
    }
    middleware.execute(registry, ctx, &call.name, call.arguments.clone())
}

/// The channel is bounded to a single admitted batch. Slow readers do not
/// delay another reader's finish event or move the model's call order.
fn stream_parallel_reads(
    registry: &ToolRegistry, middleware: &ToolExecutionMiddleware, ctx: &ToolContext,
    calls: &[nola_types::ModelToolCall], cancel: &AtomicBool, mut receive: impl FnMut(usize, MiddlewareOutcome),
) {
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::sync_channel(calls.len());
        let mut handles = Vec::with_capacity(calls.len());
        for (index, call) in calls.iter().enumerate() {
            let tx = tx.clone();
            handles.push(scope.spawn(move || {
                let out = execute_admitted_tool(registry, middleware, ctx, call, cancel);
                let _ = tx.send((index, out));
            }));
        }
        drop(tx);
        for (index, out) in rx { receive(index, out); }
        for (index, handle) in handles.into_iter().enumerate() {
            if handle.join().is_err() {
                receive(index, err_outcome("tool_panic", "parallel read-only tool thread panicked"));
            }
        }
    });
}

fn err_outcome(code: &str, msg: &str) -> MiddlewareOutcome {
    MiddlewareOutcome { result: ToolExecutionResult::err_structured(code, msg, None), reminders: Vec::new() }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SessionAccounting { pub reported: u64, pub unreported: u64, pub last: Option<PromptMeasurement> }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptMeasurement { pub model: String, pub input: Option<u64>, pub components: nola_types::RequestTokens }

struct SessionStatePersister {
    extensions: serde_json::Map<String, Value>,
    accounting: SessionAccounting,
    documents: Vec<SavedDocument>,
    run_id: Option<String>,
    session_id: String,
    key: String,
    revision: u64,
}

pub fn recover_interrupted_history(tx: &nola_store::StoreTx<'_>, session_id: &str, run_id: &str, text: &str, reasoning: &str) -> Result<(), StoreError> {
    let key = format!("session_state:{session_id}");
    let Some(mut state) = tx.get_kv(&key)? else { return Ok(()); };
    if state["run_id"] != run_id || (text.is_empty() && reasoning.is_empty()) { return Ok(()); }
    let Some(revision) = state["revision"].as_u64().and_then(|v| v.checked_add(1)) else { return Ok(()); };
    let Some(history) = state["history"].as_array_mut() else { return Ok(()); };
    match history.last().and_then(|m| m["role"].as_str()) {
        Some("user" | "tool") => history.push(json!({"role": "assistant", "content": ""})),
        Some("assistant") => {}
        _ => return Ok(()),
    }
    let Some(last) = history.last_mut() else { return Ok(()); };
    if last["tool_calls"].as_array().is_some_and(|c| !c.is_empty()) || !last["continuation"].is_null() { return Ok(()); }
    for (field, recovered) in [("content", text), ("reasoning", reasoning)] {
        let saved = last[field].as_str().unwrap_or_default();
        if recovered.len() > saved.len() && recovered.starts_with(saved) { last[field] = json!(recovered); }
    }
    state["revision"] = json!(revision);
    tx.set_kv(&key, &state)
}

impl SessionStatePersister {
    #[allow(clippy::too_many_arguments)]
    fn save(
        &mut self, store: &Store, history: &[HistoryMessage], policy: &EffectivePolicy, activated_tools: &[String],
        usage: &TokenUsage, token_calibration: f64, learned: Option<LearnedWindow>, model: &str,
    ) -> Result<(), AgentError> {
        let next_revision = self.revision.saturating_add(1);
        SavedDocument::reconcile(&mut self.documents, history);
        let val = serde_json::to_value(PersistedSessionStateRef {
            extensions: &self.extensions,
            attachment_documents: &self.documents, run_id: self.run_id.as_deref(), history, policy,
            activated_tools, usage, accounting: &self.accounting, revision: next_revision,
            token_calibration: token_calibration.clamp(1.0, 2.5),
            effective_context_window: learned.map(|w| w.tokens),
            effective_context_model: learned.map(|_| model),
            effective_context_configured: learned.map(|w| w.configured),
        }).map_err(StoreError::Json)?;
        save_session_revision(store, &self.session_id, &self.key, &val, self.revision)?;
        self.revision = next_revision;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn save_with_partial(
        &mut self, store: &Store, history: &mut Vec<HistoryMessage>, text: &str, reasoning: &str, continuing: bool,
        policy: &EffectivePolicy, activated_tools: &[String], usage: &TokenUsage,
        token_calibration: f64, learned: Option<LearnedWindow>, model: &str,
    ) -> Result<(), AgentError> {
        let has_partial = !text.is_empty() || !reasoning.is_empty();
        let mut restored = None;
        if has_partial && continuing && matches!(history.last(), Some(HistoryMessage::Assistant { tool_calls, .. }) if tool_calls.is_empty()) {
            // Recovery reads this checkpoint directly, including mid-line truncations.
            restored = history.last().cloned();
            push_or_merge_assistant_history(history, text.to_owned(), (!reasoning.is_empty()).then(|| reasoning.to_owned()), Vec::new(), None, true);
        } else if has_partial {
            history.push(HistoryMessage::Assistant {
                content: text.to_owned(), reasoning: (!reasoning.is_empty()).then(|| reasoning.to_owned()),
                tool_calls: Vec::new(), continuation: None,
            });
        }
        let res = self.save(store, history, policy, activated_tools, usage, token_calibration, learned, model);
        if has_partial { history.pop(); }
        if let Some(previous) = restored { history.push(previous); }
        res
    }
}

pub fn compact_session_now(store: &Store, llm: Option<&LlmClient>, route: Option<&ModelRouteConfig>, session_id: &str) -> Result<Value, String> {
    let _session_lock = nola_store::SessionTurnLock::acquire(store, session_id, None)
        .map_err(|e| e.to_string())?;
    let state_key = format!("session_state:{session_id}");
    let unchanged = |count: usize, tokens: usize, rev: u64| Ok(json!({
        "ok": true, "compacted": false, "conversation_id": session_id, "before_messages": count,
        "after_messages": count, "tokens_before": tokens, "tokens_after": tokens, "summary": "", "checkpoint_revision": rev,
    }));
    let Some(raw_state) = store.get_kv(&state_key).map_err(|e| e.to_string())? else { return unchanged(0, 0, 0); };
    let (mut state, _) = deserialize_persisted_session_state(store, session_id, raw_state.clone())
        .map_err(|e| format!("invalid persisted session state for '{session_id}': {e}"))?;
    let before_messages = state.history.len();
    let budget = session_budget(store.get_auto_compact_percent(), route, &raw_state);
    let report = if let (Some(client), Some(r)) = (llm, route) {
        let mut fresh_route = r.clone();
        fresh_route.data_tier = data_tier(store, &fresh_route).map_err(|e| e.to_string())?;
        compact_history_budgeted(&mut state.history, budget, 0, &|slice, limit| summarize_history_with_llm_client(store, client, &fresh_route, slice, limit), true)
    } else {
        compact_history_force(&mut state.history, budget, 0, None)
    };
    if report.saved_tokens() == 0 { return unchanged(before_messages, report.tokens_before, state.revision); }
    let summary = extract_compacted_summary(&state.history).unwrap_or_default();
    if let Some(last) = state.accounting.last.as_mut() {
        last.input = None; last.components.history = report.tokens_after; last.components.memory = 0;
    }
    let expected_rev = state.revision;
    state.revision = expected_rev.saturating_add(1);
    SavedDocument::reconcile(&mut state.attachment_documents, &state.history);
    let persisted = serde_json::to_value(&state).map_err(|e| format!("failed to serialize compacted session state: {e}"))?;
    if !store.set_kv_cas_json_revision(&state_key, &persisted, Some(expected_rev)).map_err(|e| e.to_string())? {
        return Err(format!("concurrent session update conflict while compacting '{session_id}' (expected revision {expected_rev})"));
    }
    let marker = json!({
        "compacted": true, "checkpoint_revision": state.revision, "committed_at_ms": now_ms(),
        "conversation_id": session_id, "before_messages": before_messages, "after_messages": state.history.len(),
        "tokens_before": report.tokens_before, "tokens_after": report.tokens_after, "summary": summary,
    });
    let _ = store.append_event(session_id, "compaction_marker", marker.clone(), DEFAULT_MAX_EVENTS_PER_SCOPE);
    let mut resp = marker;
    resp.as_object_mut().unwrap().insert("ok".into(), json!(true));
    Ok(resp)
}

fn data_tier(store: &Store, route: &ModelRouteConfig) -> Result<Option<nola_types::DataTrustTier>, StoreError> {
    nola_store::data_tier::connection_tier(store, &route.connection_id)
}

/// Preserve disclosure constraints on every route that may receive a child's
/// answer. Resolve the connection tier again at read and delivery time.
pub fn with_model_disclosure(
    ctx: ToolContext, store: &Store, caller: &Arc<dyn ModelCaller>, route: &ModelRouteConfig,
) -> ToolContext {
    let (caller, route, store) = (Arc::clone(caller), route.clone(), store.clone());
    ctx.with_route_disclosure(move || {
        let Ok(tier) = data_tier(&store, &route) else { return true };
        let mut current = route.clone();
        current.data_tier = tier;
        caller.discloses_externally(&current)
    })
}

pub type SourceDeliveryCheck = fn(&Store, &str, &str, bool) -> Result<bool, StoreError>;

/// What a run is told about the person and the chat. The number is the size of the model's window.
pub type StandingContext = fn(&Store, &str, usize) -> Vec<FrozenSystemBlock>;

pub struct AgentEngine {
    runtime: Option<Arc<crate::runtime::ConversationRuntime>>,
    bot_context: Option<BotContextResolver>,
    standing_context: Option<StandingContext>,
    check_source: Option<SourceDeliveryCheck>,
    atif: Option<Arc<crate::atif::AtifRecorder>>,
    store: Store,
    registry: Arc<ToolRegistry>,
    caller: Arc<dyn ModelCaller>,
}

impl AgentEngine {
    pub fn new(store: Store, registry: Arc<ToolRegistry>, caller: Arc<dyn ModelCaller>) -> Self {
        Self { store, registry, caller, runtime: None, bot_context: None, standing_context: None, check_source: None, atif: None }
    }
    pub fn with_conversation_runtime(mut self, runtime: Arc<crate::runtime::ConversationRuntime>) -> Self {
        self.runtime = Some(runtime);
        self
    }
    pub fn with_bot_context(mut self, resolve: BotContextResolver) -> Self { self.bot_context = Some(resolve); self }
    pub fn with_standing_context(mut self, resolve: StandingContext) -> Self { self.standing_context = Some(resolve); self }
    pub fn with_source_delivery_check(mut self, check: SourceDeliveryCheck) -> Self { self.check_source = Some(check); self }
    pub fn with_atif_recorder(mut self, recorder: Arc<crate::atif::AtifRecorder>) -> Self { self.atif = Some(recorder); self }
    pub fn registry(&self) -> &Arc<ToolRegistry> { &self.registry }
    pub fn store(&self) -> &Store { &self.store }

    pub fn run(&self, ctx: &ToolContext, user_prompt: &str, cfg: AgentRunConfig, on_event: impl FnMut(AgentEvent)) -> Result<AgentRunResult, AgentError> {
        self.run_with_media(ctx, user_prompt, Vec::new(), cfg, on_event)
    }
    pub fn run_with_media(&self, ctx: &ToolContext, user_prompt: &str, user_media: Vec<MediaAttachment>, cfg: AgentRunConfig, on_event: impl FnMut(AgentEvent)) -> Result<AgentRunResult, AgentError> {
        self.run_identified(ctx, user_prompt, user_media, cfg, None, on_event)
    }

    pub fn run_identified(
        &self, ctx: &ToolContext, user_prompt: &str, user_media: Vec<MediaAttachment>,
        cfg: AgentRunConfig, run_id: Option<&str>, on_event: impl FnMut(AgentEvent),
    ) -> Result<AgentRunResult, AgentError> {
        self.run_with_model_selection(ctx, user_prompt, user_media, cfg, run_id, true, on_event)
    }

    /// A caller resolving an inherited default can execute that route without
    /// turning it into a persistent choice on the first message.
    #[allow(clippy::too_many_arguments)]
    pub fn run_with_model_selection(
        &self, ctx: &ToolContext, user_prompt: &str, user_media: Vec<MediaAttachment>,
        mut cfg: AgentRunConfig, run_id: Option<&str>, pin_new_model: bool, on_event: impl FnMut(AgentEvent),
    ) -> Result<AgentRunResult, AgentError> {
        let session_id = cfg.session_id.get_or_insert_with(new_id).clone();
        // One place for conversations, subagents, goals, automations and rooms.
        if self.registry.get("read_file").is_some() {
            crate::project_instructions::refresh(&mut cfg.frozen_system_blocks, &ctx.workspace_root);
        }
        // A route that receives only the chat text gets no tools, so it hears nothing about them.
        if !cfg.route.receives_only_chat_text() {
            for block in self.registry.briefings(&ctx.clone().with_session_id(session_id.clone())) {
                cfg.frozen_system_blocks.retain(|b| b.id != block.id);
                cfg.frozen_system_blocks.push(block);
            }
        }
        for block in self.standing_context.map(|resolve| resolve(&self.store, &session_id, configured_window(&cfg.route))).unwrap_or_default() {
            // The client that sent the message may have said it for this turn.
            if !cfg.frozen_system_blocks.iter().any(|b| b.id == block.id) { cfg.frozen_system_blocks.push(block); }
        }
        cfg.frozen_system_blocks.retain(|b| b.id != "host_calendar");
        cfg.frozen_system_blocks.push(FrozenSystemBlock {
            id: "host_calendar".into(),
            text: format!("Host local date: {}. Resolve relative dates against this date. Distinguish a source's publication date from the date of this request.", chrono::Local::now().format("%Y-%m-%d (%:z)")),
        });
        cfg.frozen_system_blocks.retain(|b| b.id != "tools_withheld");
        if let Some(reason) = self.registry.withheld {
            cfg.frozen_system_blocks.push(FrozenSystemBlock { id: "tools_withheld".into(), text: reason.into() });
        }
        let started_at = now_ms();
        let cancel = Arc::clone(&cfg.cancel);
        let session_key = format!("cancel_requested:{session_id}");
        let run_key = run_id.map(|id| format!("cancel_requested_run:{session_id}:{id}"));
        let check = || poll_store_cancel_flag(&self.store, &session_key, &cancel, started_at, run_id)
            || run_key.as_ref().is_some_and(|k| poll_store_cancel_flag(&self.store, k, &cancel, 0, run_id));
        check();
        std::thread::scope(|scope| {
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let cancel = &cancel;
            scope.spawn(move || {
                while let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = wait.recv_timeout(std::time::Duration::from_millis(250)) {
                    if cancel.load(Ordering::Acquire) || check() { break; }
                }
            });
            let result = self.run_session(ctx, user_prompt, user_media, cfg, on_event, &session_id, run_id, started_at, pin_new_model);
            drop(done);
            result
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_compacted(
        &self, session_id: &str, before: usize, after: usize, micro: usize, summary: usize,
        reason: Option<&str>, on_event: &mut impl FnMut(AgentEvent),
    ) {
        self.emit_and_persist(session_id, AgentEvent::Compacted {
            tokens_before: before, tokens_after: after, micro_tools: micro, summary_messages: summary,
        }, on_event);
        if let Some(ref atif) = self.atif {
            let mut meta = json!({"tokens_before": before, "tokens_after": after, "micro_tools": micro, "summary_messages": summary});
            if let Some(r) = reason { meta["reason"] = json!(r); }
            atif.record_system_step(&format!("[Nola compaction] {before} -> {after} tokens (micro_tools={micro}, summary_messages={summary})"), Some(meta));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn run_session(
        &self, ctx: &ToolContext, user_prompt: &str, user_media: Vec<MediaAttachment>, mut cfg: AgentRunConfig,
        mut on_event: impl FnMut(AgentEvent), session_id: &str, run_id: Option<&str>, now: i64, pin_new_model: bool,
    ) -> Result<AgentRunResult, AgentError> {
        let session_id = session_id.to_owned();
        let guidance = self.runtime.as_ref().filter(|_| cfg.json_schema.is_none())
            .and_then(|rt| rt.attach_guidance(&self.store, &session_id, &cfg.cancel));
        // The choices in the settings count for every run, also for one that already began.
        cfg.route.data_tier = data_tier(&self.store, &cfg.route)?;
        cfg.policy.apply_saved_limits(&self.store);
        let registry = if cfg.route.receives_only_chat_text() { Arc::default() } else { Arc::clone(&self.registry) };
        let mut run_ctx = with_model_disclosure(ctx.clone(), &self.store, &self.caller, &cfg.route)
            .with_session_id(session_id.clone())
            .with_cancel(Arc::clone(&cfg.cancel));
        // Later turns still mention these outputs, so they are kept with the chat.
        if let Some(outputs) = crate::tool_outputs(&self.store) { run_ctx.output_store = Arc::new(outputs); }
        let activities = Arc::new(TurnActivities::default());
        let _activity_guard = CancelTurnActivities(&activities, &cfg.cancel);
        // A nested turn must not inherit its parent's leases.
        run_ctx.turn_activities = cfg.json_schema.is_none().then(|| Arc::clone(&activities));
        run_ctx.delegation = registry.get("dispatch_external_work").map(|_| Arc::new(registry.delegation()));
        // The final registry already reflects toolsets, expert allowlists and
        // platform restrictions. Discover sources here for every entry point.
        if cfg.json_schema.is_none() {
            let external = run_ctx.model_discloses_externally();
            for handler in registry.source_readers() {
                if let Some(reader) = handler.source_reader() {
                    cfg.frozen_system_blocks.extend(reader.context(&session_id, external));
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            run_ctx.desktop_approval = cfg.approval.clone();
        }
        let mut notified = std::collections::BTreeSet::new();
        run_ctx.network_allowed =
            run_ctx.network_allowed && cfg.policy.network_allowed && cfg.host_capabilities.network_allowed;

        let _session_lock = if cfg.resume {
            Some(lock_turn(&self.store, &session_id, &cfg.cancel)?)
        } else {
            None
        };

        let state_key = format!("session_state:{session_id}");
        let mut active_policy = cfg.policy.clone();
        let mut catalog = ToolCatalog::build_initial(&registry, cfg.host_capabilities, cfg.force_tool_set);
        let mut session_usage = TokenUsage::default();
        let mut accounting = SessionAccounting::default();
        let mut state_revision: u64 = 0;
        let mut token_calibration: f64 = 1.0;
        let configured_context_window = configured_window(&cfg.route);
        let mut learned_context_window: Option<usize> = None;
        let mut documents = Vec::new();
        let mut extensions = serde_json::Map::new();
        let mut history: Vec<HistoryMessage> = if cfg.resume {
            if let Some(val) = self.store.get_kv(&state_key)? {
                match deserialize_persisted_session_state(&self.store, &session_id, val) {
                    Ok((saved, recovered_legacy)) => {
                        let _ = &saved.policy;
                        catalog.restore_activated(&saved.activated_tools, &registry);
                        learned_context_window = saved.learned_window(&cfg.route);
                        session_usage = saved.usage;
                        accounting = saved.accounting;
                        accounting.last = None;
                        state_revision = saved.revision;
                        if saved.token_calibration.is_finite() { token_calibration = saved.token_calibration.clamp(1.0, 2.5); }
                        extensions = saved.extensions;
                        documents = saved.attachment_documents;
                        if recovered_legacy && saved.history.is_empty() { hydrate_history_from_events(&self.store, &session_id, user_prompt) } else { saved.history }
                    }
                    Err(err) => return Err(unreadable_session(&session_id, err)),
                }
            } else { Vec::new() }
        } else {
            if let Some(val) = self.store.get_kv(&state_key)? { state_revision = val.get("revision").and_then(Value::as_u64).unwrap_or(0); }
            Vec::new()
        };

        // Restore the old prefix first. Newly available tools are appended,
        // never selected by matching the user's prompt.
        if cfg.json_schema.is_none() {
            catalog.activate_tail(&registry.session_tools(&session_id), &registry);
        }
        if cfg.frozen_system_blocks.iter().any(|b| b.id == "active_expert_mentions") {
            catalog.activate_tail(&["delegate_expert".into()], &registry);
        }
        if cfg.frozen_system_blocks.iter().any(|b| b.conversation_source_id().is_some()) {
            catalog.activate_tail(&["document_search".into()], &registry);
        }

        self.store.with_write_tx(|tx| {
            if tx.conversation_deleted(&session_id)? {
                return Err(StoreError::Other("conversation_deleted".into()));
            }
            let existing = tx.get_session(&session_id)?;
            let title = crate::conversation_title::run_title(tx, &session_id, existing.as_ref().map(|s| s.title.as_str()), user_prompt)?;
            let workspace_root = existing.as_ref().filter(|s| cfg.resume && !s.workspace_root.trim().is_empty())
                .map(|s| s.workspace_root.clone()).unwrap_or_else(|| run_ctx.workspace_root.display().to_string());
            // The run can use an execution alias, a Bot default, or a one-shot override.
            let (model_connection, model_id) = if let Some(session) = &existing {
                (session.model_connection.clone(), session.model_id.clone())
            } else if pin_new_model {
                (Some(cfg.route.connection_id.clone()), Some(cfg.route.model.clone()))
            } else {
                (None, None)
            };
            tx.upsert_session(&Session {
                id: session_id.clone(), title, workspace_root,
                model_connection, model_id,
                created_at_ms: existing.map_or(now, |s| s.created_at_ms), updated_at_ms: now,
            })
        })?;

        self.emit_and_persist(&session_id, AgentEvent::SessionStarted { session_id: session_id.clone(), model: cfg.route.model.clone() }, &mut on_event);
        if let Some(ref atif) = self.atif {
            if !atif.is_subagent() { atif.set_session_id(&session_id); atif.record_user_step(user_prompt); }
        }

        let question = HistoryMessage::User { content: user_prompt.to_string(), media: user_media };
        let uploaded = SavedDocument::capture(&run_ctx, &question, history.len());
        for doc in &documents { doc.restore(&mut run_ctx, &history); }
        documents.extend(uploaded);
        history.push(question);

        active_policy.apply_durable_grants(&self.store, &session_id, &run_ctx.workspace_root);
        if self.store.get_kv(&format!("plan_mode:{session_id}")).ok().flatten().is_some() {
            active_policy.plan_mode = is_plan_mode(&self.store, &session_id);
        }

        let mut mw_builder = ToolExecutionMiddleware::new(active_policy.clone(), cfg.hooks, cfg.approval)
            .with_persistence(self.store.clone(), session_id.clone());
        if session_id.starts_with("sub_") {
            if let Some(parent_sid) = nola_store::conversation_access::lineage(&self.store, &session_id).ok().and_then(|c| c.get(1).cloned()) {
                mw_builder = mw_builder.with_parent_session(parent_sid);
            }
        }
        let middleware = Arc::new(mw_builder);

        let nested_effects: Arc<Mutex<Vec<ResourceEffect>>> = Arc::new(Mutex::new(Vec::new()));
        let nested_reminders: Arc<Mutex<Vec<RuntimeReminder>>> = Arc::new(Mutex::new(Vec::new()));
        let live_workspace: Arc<RwLock<PathBuf>> = Arc::new(RwLock::new(run_ctx.workspace_root.clone()));
        let base_inner_ctx = run_ctx.clone();
        let code_mode_dispatcher: CodeModeDispatcher = {
            let (reg, mw, eff_buf, rem_buf, ws_lock) = (Arc::clone(&registry), Arc::clone(&middleware), Arc::clone(&nested_effects), Arc::clone(&nested_reminders), Arc::clone(&live_workspace));
            Arc::new(move |tool_name: &str, args: Value| -> Result<Value, String> {
                // Nested JS can transform tool output and lose the source IDs
                // required by the per-request and fallback disclosure checks.
                if source_result(tool_name) {
                    return Err("Call this data source tool directly, outside code_exec.".into());
                }
                let mut inner_ctx = base_inner_ctx.clone();
                inner_ctx.workspace_root = ws_lock.read().map(|g| g.clone()).unwrap_or_else(|p| p.into_inner().clone());
                let outcome = mw.execute(&reg, &inner_ctx, tool_name, args);
                if !outcome.reminders.is_empty() { if let Ok(mut b) = rem_buf.lock() { b.extend(outcome.reminders); } }
                if !outcome.result.effects.is_empty() { if let Ok(mut b) = eff_buf.lock() { b.extend(outcome.result.effects.clone()); } }
                if outcome.result.is_error { Err(outcome.result.payload.to_model_string()) } else { Ok(outcome.result.payload.to_model_value()) }
            })
        };
        let available_tool_names: Vec<String> = registry.all_specs().into_iter().map(|s| s.schema.name).filter(|n| n != "code_exec" && !source_result(n)).collect();
        let mut run_ctx = run_ctx.with_code_mode_dispatcher(code_mode_dispatcher, available_tool_names);

        let mut effective_context_window = learned_context_window.unwrap_or(configured_context_window);
        let mut budget = build_route_budget(&cfg.route, effective_context_window, self.store.get_auto_compact_percent());
        let (mut loop_guard, mut compaction_breaker, mut verification_tracker) = (LoopGuard::default(), CompactionLoopBreaker::default(), VerificationClosureTracker::default());
        let mut pending_reminders: Vec<RuntimeReminder> = Vec::new();

        for dec in middleware.hooks.run_event_cancellable(HookEvent::SessionStart, "session", &json!({"session_id": session_id, "model": cfg.route.model, "resume": cfg.resume}), run_ctx.cancel.as_deref()) {
            match dec {
                HookDecision::InjectContext { text } => pending_reminders.push(RuntimeReminder { tag: "session_start_hook".into(), text }),
                HookDecision::Block { reason } => return Err(AgentError::SchemaValidation(format!("SessionStart hook blocked run: {reason}"))),
                HookDecision::Allow | HookDecision::ModifyInput { .. } => {}
            }
        }
        if cfg.auto_recall_memory && !cfg.route.receives_only_chat_text() && !nola_store::conversation_access::blocked(&self.store, &session_id)?.contains("memory") {
            let recall_query = extract_context_aware_recall_query(user_prompt, &history);
            let mem_budget = (budget.prompt_token_limit() / 25).clamp(256, 1_500);
            let recalled = recall_scoped_memories(&self.store, &recall_query, &run_ctx.workspace_root, &session_id, 6, mem_budget, self.caller.discloses_externally(&cfg.route));
            if !recalled.is_empty() {
                pending_reminders.push(RuntimeReminder { tag: "recalled_memory".into(), text: format!("Relevant persisted memories:\n{}", recalled.join("\n")) });
            }
        }

        // Keep the identity and pinned memory in the stable prefix. Volatile
        // matches are request-only and never appended to persisted history.
        let query = if cfg.auto_recall_memory { user_prompt } else { "" };
        let refresh_bot = |prefix: &mut Vec<FrozenSystemBlock>, tail: &mut Vec<RuntimeReminder>, visible: &[HistoryMessage]| {
            let Some(resolve) = self.bot_context else { return };
            BotPrompt::replace(prefix, tail, resolve(&self.store, &session_id, query, visible));
        };
        refresh_bot(&mut cfg.frozen_system_blocks, &mut pending_reminders, &history);

        let (mut total_usage, mut all_effects, mut all_tool_media, mut final_text) = (TokenUsage::default(), Vec::new(), Vec::<MediaAttachment>::new(), String::new());
        let (mut accumulated_text_segments, mut prior_step_trailing_newlines): (Vec<String>, Option<usize>) = (Vec::new(), None);
        let (mut steps, mut consecutive_output_limits, mut consecutive_empty_responses, mut consecutive_malformed_tool_calls) = (0usize, 0, 0, 0);
        let (mut cancelled, mut stop_reason): (bool, Option<String>) = (false, None);
        let mut ran_tools = false;
        let execution_deadline_ms: Option<i64> = std::env::var("NOLA_EXECUTION_DEADLINE_UNIX_MS").ok().and_then(|s| s.trim().parse().ok()).filter(|&v| v > 0);
        let (mut deadline_warn_180_sent, mut deadline_warn_60_sent) = (false, false);

        // Foreground work can signal the next useful inference. Keep the
        // wait interruptible, bounded, and shared with early completion recovery.
        let mut await_activity = || {
            let started = std::time::Instant::now();
            while !cfg.cancel.load(Ordering::Acquire)
                && !guidance.as_ref().is_some_and(|g| g.has_pending())
                && !cfg.inbox.as_ref().is_some_and(|q| q.lock().is_ok_and(|v| !v.is_empty()))
                && !execution_deadline_ms.is_some_and(|limit| now_ms() >= limit.saturating_sub(5_000))
                && started.elapsed() < std::time::Duration::from_secs(120)
            {
                match activities.poll(&mut notified) {
                    Activity::Finished => break,
                    Activity::Waiting => std::thread::sleep(std::time::Duration::from_millis(250)),
                    Activity::Ready { key, notice } => return Some((key, notice)),
                }
            }
            None
        };

        let mut active_route = cfg.route.clone();
        active_route.context_window = effective_context_window;
        let sid_hash = &sha256_hex(session_id.as_bytes())[..16];
        active_route.prompt_cache_key = match active_route.prompt_cache_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(base) if base.ends_with(sid_hash) => Some(base.to_string()),
            Some(base) => Some(format!("{}:{sid_hash}", base.chars().take(47).collect::<String>())),
            None => Some(format!("nola:{sid_hash}")),
        };
        let mut persister = SessionStatePersister {
            extensions, accounting, documents, run_id: run_id.map(str::to_owned),
            session_id: session_id.clone(), key: state_key, revision: state_revision,
        };
        macro_rules! save_state {
            () => {
                persister.save(&self.store, &history, &active_policy, catalog.active_names(), &session_usage, token_calibration, learned_context_window.map(|tokens| LearnedWindow { tokens, configured: configured_context_window }), &active_route.model)?
            };
        }
        save_state!();

        'turn: loop {
            if cfg.cancel.load(Ordering::Relaxed) { cancelled = true; break; }
            if let Some(deadline_ms) = execution_deadline_ms {
                let rem = (deadline_ms.saturating_sub(now_ms())) / 1_000;
                if rem <= 60 && !deadline_warn_60_sent {
                    deadline_warn_60_sent = true; deadline_warn_180_sent = true;
                    pending_reminders.push(RuntimeReminder {
                        tag: "time_budget_final".into(),
                        text: format!("Time budget warning: ~{}s remaining before hard timeout. Immediately write/save your best working deliverable(s), run a quick verification check, and conclude.", rem.max(0)),
                    });
                } else if rem <= 180 && !deadline_warn_180_sent {
                    deadline_warn_180_sent = true;
                    pending_reminders.push(RuntimeReminder {
                        tag: "time_budget".into(),
                        text: format!("Time budget notice: ~{rem}s remaining. Stop broad exploration, converge on your solution, ensure all required output files are written to disk, and verify them."),
                    });
                }
            }
            if let Some(inbox) = &cfg.inbox {
                if let Ok(mut q) = inbox.lock() {
                    for msg in q.drain(..).filter(|m| !m.trim().is_empty()) {
                        history.push(HistoryMessage::User { content: msg, media: Vec::new() });
                    }
                }
            }
            if cfg.max_steps > 0 && steps >= cfg.max_steps {
                stop_reason = Some("max_steps".into());
                let _ = self.store.append_event(&session_id, "max_steps_reached", json!({"session_id": session_id, "steps": steps, "max_steps": cfg.max_steps}), DEFAULT_MAX_EVENTS_PER_SCOPE);
                break;
            }
            steps += 1;
            if let Some(inbox) = &guidance {
                for content in inbox.before_step(cfg.max_steps > 0 && steps >= cfg.max_steps) {
                    history.push(HistoryMessage::User { content, media: Vec::new() });
                }
            }

            let tools = catalog.compile_preserving_prefix_order(&registry);
            let raw_overhead = estimate_request_tokens(&StructuredModelRequest {
                frozen_system_prefix: cfg.frozen_system_blocks.clone(), prefix_stable_tools: tools.clone(),
                history: Vec::new(), ephemeral_tail_reminders: pending_reminders.clone(),
                max_output_tokens: budget.reserved_output_tokens, json_schema: cfg.json_schema.clone(),
            });
            let mut calibrated_budget = calibrate_budget(budget, token_calibration);

            if !compaction_breaker.is_blocked() {
                let micro_trigger = calibrated_budget.history_budget(raw_overhead, calibrated_budget.micro_compact_threshold());
                let summary_trigger = calibrated_budget.history_budget(raw_overhead, calibrated_budget.auto_compact_threshold());
                let pre_tokens = crate::compaction::estimate_history_tokens(&history);
                if pre_tokens > micro_trigger {
                    let summarize_route = active_route.clone();
                    let comp = compact_history_with_flush(&mut history, calibrated_budget, raw_overhead,
                        &|slice, limit| summarize_history_with_caller(&self.store, self.caller.as_ref(), &summarize_route, slice, limit, Some(Arc::clone(&cfg.cancel))), None, false);
                    if pre_tokens > summary_trigger || comp.saved_tokens() > 0 {
                        compaction_breaker.record_attempt(comp.tokens_before, comp.tokens_after);
                    }
                    if comp.saved_tokens() > 0 {
                        if comp.summary_compacted_messages > 0 {
                            refresh_bot(&mut cfg.frozen_system_blocks, &mut pending_reminders, &history);
                        }
                        self.emit_compacted(&session_id, comp.tokens_before, comp.tokens_after, comp.micro_compacted_tools, comp.summary_compacted_messages, None, &mut on_event);
                    }
                }
            }

            let completed_jobs = run_ctx.shell.drain_completed_notices(&session_id);
            if !completed_jobs.is_empty() {
                let summary = completed_jobs.iter().map(|n| {
                    let tail = if !n.stderr_tail.trim().is_empty() && n.exit_code != 0 { n.stderr_tail.trim() } else { n.stdout_tail.trim() };
                    let clipped: String = tail.chars().rev().take(400).collect::<String>().chars().rev().collect();
                    if clipped.is_empty() { format!("- {} exited with status {} ({}ms): {}", n.job_id, n.exit_code, n.duration_ms, n.command) }
                    else { format!("- {} exited with status {} ({}ms): {}\n  tail: {}", n.job_id, n.exit_code, n.duration_ms, n.command, clipped) }
                }).collect::<Vec<_>>().join("\n");
                pending_reminders.push(RuntimeReminder { tag: "background_job_completed".into(), text: format!("Background shell job(s) finished:\n{summary}") });
            }
            if steps == 1 && tools.iter().any(|s| s.name == "memory_search") {
                pending_reminders.push(RuntimeReminder {
                    tag: "memory_lookup_guidance".into(),
                    text: "For questions about the user's saved information, check memory_search before saying a detail is unknown or missing. A different language can hide lexical matches. When explicitly asked to verify with memory_search, call it even if the reminder contains a match. Respect requests not to use memory.".into(),
                });
            }

            if steps == 1 && tools.iter().any(|s| s.name == "verify_work") {
                pending_reminders.push(RuntimeReminder {
                    tag: "paired_worker_guidance".into(),
                    text: "For requests involving paired devices or child Bots, the live directory is verify_work(action=nodes). Use it first, never memory or local files. Then submit one dispatch with all checks. Use jobs[].summary from completed receipts for the final answer.".into(),
                });
            }
            let step_reminders = std::mem::take(&mut pending_reminders);
            active_route.data_tier = data_tier(&self.store, &active_route)?;
            let mut request = StructuredModelRequest {
                frozen_system_prefix: cfg.frozen_system_blocks.clone(), prefix_stable_tools: tools.clone(),
                history: history.clone(), ephemeral_tail_reminders: step_reminders,
                max_output_tokens: budget.reserved_output_tokens, json_schema: cfg.json_schema.clone(),
            };
            let restrict = {
                let (store, owner, check_source, reg, dc) = (self.store.clone(), session_id.clone(), self.check_source, Arc::clone(&registry), Arc::clone(&self.caller));
                let parent_disclosure = ctx.disclosure_check();
                Arc::new(move |dr: &mut ModelRouteConfig, req: &mut StructuredModelRequest| -> Result<(), StoreError> {
                    dr.data_tier = data_tier(&store, dr)?;
                    if dr.receives_only_chat_text() {
                        req.keep_only_chat_text();
                        return Ok(());
                    }
                    let external = dc.discloses_externally(dr) || parent_disclosure.as_ref().is_some_and(|check| check());
                    restrict_sources(&reg, &owner, external, req);
                    let ids: Vec<_> = req.frozen_system_prefix.iter()
                        .filter_map(|block| block.conversation_source_id()).collect();
                    if !ids.is_empty() {
                        let mut allowed = std::collections::BTreeSet::new();
                        for reader in reg.source_readers().filter_map(|h| h.source_reader()) {
                            allowed.extend(reader.permitted_context(&owner, external, &ids));
                        }
                        // Preserve explicit delivery guards for embedders.
                        if let Some(check) = check_source {
                            for id in &ids {
                                if !check(&store, &owner, id, external)? {
                                    allowed.remove(*id);
                                } else if reg.get("document_search").is_none() {
                                    allowed.insert((*id).to_owned());
                                }
                            }
                        }
                        req.frozen_system_prefix.retain(|block|
                            block.conversation_source_id().is_none_or(|id| allowed.contains(id)));
                    }
                    let scope = nola_store::conversation_access::scope(&store, &owner)?;
                    if !scope.bot.inherits_all() {
                        req.prefix_stable_tools.retain(|s| reg.bot_allows(&s.name, &scope.bot));
                    }
                    let groups = scope.groups;
                    req.ephemeral_tail_reminders.retain(|r| r.tag != "web_disabled" &&
                        !(r.tag == "paired_worker_guidance" && groups.contains("web")));
                    if groups.contains("web") {
                        req.ephemeral_tail_reminders.push(RuntimeReminder { tag: "web_disabled".into(), text: nola_types::conversation_access::WEB_DISABLED_GUIDANCE.into() });
                    }
                    if !groups.is_empty() {
                        req.prefix_stable_tools.retain(|s| reg.get(&s.name).is_some_and(|h| !nola_types::conversation_access::spec_blocked(&groups, &h.spec())));
                        if groups.contains("memory") {
                            BotPrompt::remove_memory(&mut req.frozen_system_prefix, &mut req.ephemeral_tail_reminders);
                            req.ephemeral_tail_reminders.retain(|r| !matches!(r.tag.as_str(), "recalled_memory" | "memory_lookup_guidance"));
                        }
                    }
                    Ok(())
                })
            };
            let mut phys_route = active_route.clone();
            restrict(&mut phys_route, &mut request)?;
            let mut components = nola_types::request_tokens(&request);
            let calibrated_est_input = ((components.total() as f64) * token_calibration).ceil() as usize;
            request.max_output_tokens = budget.clamp_output_limit_for_input(calibrated_est_input);

            // Only a length-limited text response continues the same paragraph.
            // A new user message, a tool boundary and schema replies keep their own rules.
            let prior = accumulated_text_segments.last().filter(|previous| {
                consecutive_output_limits > 0 && cfg.json_schema.is_none()
                    && matches!(history.last(), Some(HistoryMessage::Assistant { content, tool_calls, .. })
                        if tool_calls.is_empty() && content.ends_with(previous.as_str()))
            }).cloned();
            let prior = prior.as_deref();
            let continuing = prior.is_some();
            // A reset takes the reply back to the last tool call. What came before the cut stays.
            let reset_stream = |on_event: &mut dyn FnMut(AgentEvent)| {
                on_event(AgentEvent::StreamReset);
                if let Some(text) = prior { on_event(AgentEvent::TextDelta { delta: text.to_owned() }); }
            };
            let spacing = if continuing { None } else { prior_step_trailing_newlines };
            let stream_reset_flag = Arc::new(AtomicBool::new(false));
            let (mut step_streamed_text, mut step_streamed_trailing_newlines, mut overflow_halvings) = (false, 0usize, 0usize);
            let (mut retried_output_clamp, mut retried_image_fallback, mut retried_sampling_fallback) = (false, false, false);
            let resp = loop {
                let mut resume = Resume::new(prior);
                let (mut partial_text, mut partial_reasoning) = (String::new(), String::new());
                let (mut last_checkpoint, mut last_checkpoint_bytes, mut checkpoint_error) = (None::<std::time::Instant>, 0usize, None);
                let attempt_cancel = Arc::new(AtomicBool::new(cfg.cancel.load(Ordering::SeqCst)));
                let (sr_cb, phys) = (Arc::clone(&stream_reset_flag), Arc::clone(&restrict));
                let (caller, credentials) = (Arc::clone(&self.caller), self.store.clone());
                let call_params = CallParams {
                    before_send: Some(Arc::new(move |route, r| {
                        caller.renew_credentials(&credentials, route);
                        phys(route, r).map_err(|e| LlmError::Wire(e.to_string()))
                    })),
                    generation: GenerationParams::default(), fallbacks: Vec::new(),
                    cancel: Some(Arc::clone(&attempt_cancel)),
                    on_stream_reset: Some(Arc::new(move || sr_cb.store(true, Ordering::SeqCst))),
                    on_retry: None,
                };
                let cancel_bridge_done = Arc::new((Mutex::new(false), Condvar::new()));
                let cancel_bridge_handle = {
                    let (p_cancel, c_cancel, done) = (Arc::clone(&cfg.cancel), Arc::clone(&attempt_cancel), Arc::clone(&cancel_bridge_done));
                    std::thread::spawn(move || {
                        let (lock, cvar) = &*done;
                        let mut finished = lock.lock().unwrap();
                        while !*finished {
                            if p_cancel.load(Ordering::SeqCst) { c_cancel.store(true, Ordering::SeqCst); break; }
                            finished = cvar.wait_timeout(finished, std::time::Duration::from_millis(25)).unwrap().0;
                        }
                    })
                };
                let mut checkpoint = |hist: &mut Vec<HistoryMessage>, txt: &str, rsn: &str| {
                    persister.save_with_partial(&self.store, hist, txt, rsn, continuing, &active_policy, catalog.active_names(), &session_usage, token_calibration, learned_context_window.map(|tokens| LearnedWindow { tokens, configured: configured_context_window }), &active_route.model)
                };
                let response = self.caller.call_cancellable(&active_route, &request, &call_params, cfg.stream, &mut |delta| {
                    if checkpoint_error.is_some() { return; }
                    if stream_reset_flag.swap(false, Ordering::SeqCst) {
                        partial_text.clear(); partial_reasoning.clear(); last_checkpoint_bytes = 0;
                        resume = Resume::new(prior);
                        step_streamed_text = false; step_streamed_trailing_newlines = 0;
                        if last_checkpoint.take().is_some() {
                            if let Err(err) = checkpoint(&mut history, "", "") {
                                checkpoint_error = Some(err); attempt_cancel.store(true, Ordering::SeqCst); return;
                            }
                        }
                        reset_stream(&mut on_event);
                    }
                    match delta {
                        ModelStreamDelta::Text(t) if !t.is_empty() => {
                            let Some(t) = resume.next(&t) else { return };
                            partial_text.push_str(&t);
                            emit_step_text_delta(t, spacing, &mut step_streamed_text, &mut step_streamed_trailing_newlines, &mut on_event);
                        }
                        ModelStreamDelta::Reasoning(r) if !r.is_empty() => {
                            partial_reasoning.push_str(&r);
                            on_event(AgentEvent::ReasoningDelta { delta: r });
                        }
                        ModelStreamDelta::HostedToolStarted { name } => { on_event(AgentEvent::HostedToolStarted { name }); return; }
                        _ => return,
                    }
                    let partial_bytes = partial_text.len() + partial_reasoning.len();
                    let interval = match history.len() { 0..=40 => 2, 41..=120 => 4, _ => 6 };
                    if checkpoint_error.is_none() && partial_bytes > last_checkpoint_bytes && last_checkpoint.is_none_or(|at| at.elapsed().as_secs() >= interval) {
                        if let Err(err) = checkpoint(&mut history, &partial_text, &partial_reasoning) {
                            checkpoint_error = Some(err); attempt_cancel.store(true, Ordering::SeqCst);
                        }
                        last_checkpoint = Some(std::time::Instant::now());
                        last_checkpoint_bytes = partial_bytes;
                    }
                });
                { let (lock, cvar) = &*cancel_bridge_done; *lock.lock().unwrap() = true; cvar.notify_all(); }
                let _ = cancel_bridge_handle.join();
                if let Some(err) = checkpoint_error { return Err(err); }
                if response.is_ok() && stream_reset_flag.swap(false, Ordering::SeqCst) {
                    partial_text.clear(); partial_reasoning.clear(); step_streamed_text = false; step_streamed_trailing_newlines = 0;
                    if last_checkpoint.is_some() { checkpoint(&mut history, "", "")?; }
                    reset_stream(&mut on_event);
                }
                match response {
                    Ok(mut r) => {
                        resume.whole(&mut r.content);
                        if r.stop_reason == ModelStopReason::OutputLimit {
                            r.content.truncate(settled(&r.content, prior.is_none_or(|text| text.ends_with('\n'))));
                        }
                        // What was held back still belongs to an answer that ends by itself.
                        if step_streamed_text && !resume.pending.is_empty() {
                            if let Some(tail) = r.content.strip_prefix(&partial_text) {
                                emit_step_text_delta(tail.into(), spacing, &mut step_streamed_text, &mut step_streamed_trailing_newlines, &mut on_event);
                            }
                        }
                        break r;
                    }
                    Err(error) if overflow_halvings < MAX_DYNAMIC_OVERFLOW_HALVINGS && is_context_overflow_error(&error) => {
                        drop(checkpoint);
                        let prev_max_output = request.max_output_tokens;
                        let raw_err = match &error { LlmError::Status { body, .. } => Some(body.as_str()), LlmError::Wire(m) => Some(m.as_str()), _ => None };
                        let reported_ctx = raw_err.and_then(nola_types::extract_context_limit_from_overflow_error);
                        let reported_prompt = raw_err.and_then(nola_types::extract_prompt_tokens_from_overflow_error);

                        if !retried_output_clamp {
                            let safe_room = reported_ctx.map_or(effective_context_window, |w| w.min(effective_context_window))
                                .saturating_sub(reported_prompt.unwrap_or(calibrated_est_input)).saturating_sub(256);
                            if safe_room >= 1_024 && safe_room < request.max_output_tokens {
                                if let Some(w) = reported_ctx.filter(|&w| w < effective_context_window) {
                                    effective_context_window = w; learned_context_window = Some(w); active_route.context_window = w;
                                    budget = build_route_budget(&active_route, w, self.store.get_auto_compact_percent());
                                    calibrated_budget = calibrate_budget(budget, token_calibration);
                                }
                                request.max_output_tokens = safe_room; retried_output_clamp = true;
                                if last_checkpoint.is_some() { reset_stream(&mut on_event); }
                                step_streamed_text = false; step_streamed_trailing_newlines = 0;
                                continue;
                            }
                        }

                        let (mut total_before, mut last_after, mut total_micro, mut total_summary, mut made_progress) = (None, 0usize, 0usize, 0usize, false);
                        let mut hint = raw_err;
                        while overflow_halvings < MAX_DYNAMIC_OVERFLOW_HALVINGS {
                            let prev_window = effective_context_window;
                            let same_win = overflow_halvings == 0 && reported_ctx.is_some_and(|w| w >= prev_window);
                            effective_context_window = if same_win { hint.take(); prev_window }
                                else if let Some(h) = hint.take() { next_context_window_on_overflow(prev_window, Some(h)) }
                                else { halve_context_window_on_overflow(prev_window) };
                            overflow_halvings += 1;
                            if effective_context_window < prev_window { learned_context_window = Some(effective_context_window); }
                            active_route.context_window = effective_context_window;
                            budget = build_route_budget(&active_route, effective_context_window, self.store.get_auto_compact_percent());
                            calibrated_budget = calibrate_budget(budget, token_calibration);
                            let forced = compact_history_with_flush(&mut history, calibrated_budget, raw_overhead,
                                &|s, l| summarize_history_with_caller(&self.store, self.caller.as_ref(), &active_route, s, l, Some(Arc::clone(&cfg.cancel))), None, true);
                            total_before.get_or_insert(forced.tokens_before);
                            last_after = forced.tokens_after;
                            total_micro = total_micro.saturating_add(forced.micro_compacted_tools);
                            total_summary = total_summary.saturating_add(forced.summary_compacted_messages);
                            if forced.saved_tokens() > 0 || budget.reserved_output_tokens < prev_max_output { made_progress = true; break; }
                            if effective_context_window == prev_window && !same_win { break; }
                        }
                        if !made_progress {
                            persister.save_with_partial(&self.store, &mut history, &partial_text, &partial_reasoning, continuing, &active_policy, catalog.active_names(), &session_usage, token_calibration, learned_context_window.map(|tokens| LearnedWindow { tokens, configured: configured_context_window }), &active_route.model)?;
                            return Err(AgentError::Llm(error));
                        }
                        if last_checkpoint.is_some() { reset_stream(&mut on_event); }
                        if let Some(before) = total_before.filter(|&b| b > last_after) {
                            self.emit_compacted(&session_id, before, last_after, total_micro, total_summary, Some("context_overflow_recovery"), &mut on_event);
                        }
                        token_calibration = (token_calibration * 1.25).clamp(1.0, 2.5);
                        save_state!();
                        request.history = history.clone();
                        if total_summary > 0 {
                            refresh_bot(&mut cfg.frozen_system_blocks, &mut request.ephemeral_tail_reminders, &history);
                            request.frozen_system_prefix.clone_from(&cfg.frozen_system_blocks);
                        }
                        restrict(&mut active_route, &mut request)?;
                        components = nola_types::request_tokens(&request);
                        request.max_output_tokens = budget.clamp_output_limit_for_input((components.total() as f64 * token_calibration).ceil() as usize);
                        step_streamed_text = false; step_streamed_trailing_newlines = 0;
                    }
                    Err(error) if !retried_image_fallback && active_route.capabilities.image_input && nola_llm::request_has_image_media(&request) && nola_llm::is_image_input_unsupported_error(&error) => {
                        active_route.capabilities.image_input = false;
                        if last_checkpoint.is_some() { reset_stream(&mut on_event); }
                        checkpoint(&mut history, "", "")?;
                        request.history = history.clone();
                        restrict(&mut active_route, &mut request)?;
                        components = nola_types::request_tokens(&request);
                        step_streamed_text = false; step_streamed_trailing_newlines = 0; retried_image_fallback = true;
                    }
                    Err(error) if !retried_sampling_fallback && active_route.capabilities.sampling_parameters
                        && (active_route.temperature.is_some() || active_route.top_p.is_some() || active_route.top_k.is_some()
                            || !active_route.generation.is_unset())
                        && nola_llm::is_sampling_parameter_unsupported_error(&error) => {
                        active_route.capabilities.sampling_parameters = false;
                        active_route.temperature = None; active_route.top_p = None; active_route.top_k = None;
                        if last_checkpoint.is_some() { reset_stream(&mut on_event); }
                        checkpoint(&mut history, "", "")?;
                        step_streamed_text = false; step_streamed_trailing_newlines = 0; retried_sampling_fallback = true;
                    }
                    Err(error) => {
                        checkpoint(&mut history, &partial_text, &partial_reasoning)?;
                        if matches!(error, LlmError::Cancelled) {
                            if !partial_text.is_empty() { append_reply(&mut accumulated_text_segments, partial_text, continuing); }
                            cancelled = true; break 'turn;
                        }
                        return Err(AgentError::Llm(error));
                    }
                }
            };

            let prior_spacing = prior_step_trailing_newlines;
            if !resp.content.trim().is_empty() {
                if cfg.stream && !step_streamed_text {
                    emit_step_text_delta(resp.content.clone(), spacing, &mut step_streamed_text, &mut step_streamed_trailing_newlines, &mut on_event);
                }
                append_reply(&mut accumulated_text_segments, resp.content.clone(), continuing);
                prior_step_trailing_newlines = Some(resp.content.chars().rev().take_while(|&c| c == '\n').count());
            } else if step_streamed_text {
                prior_step_trailing_newlines = Some(step_streamed_trailing_newlines);
            }

            let reported_input_tokens = resp.usage.prompt_tokens(active_route.protocol == ModelProtocol::AnthropicMessages);
            let stats = &mut persister.accounting;
            let count = if resp.usage.usage_reported { &mut stats.reported } else { &mut stats.unreported };
            *count = count.saturating_add(1);
            stats.last = Some(PromptMeasurement {
                model: active_route.model.clone(),
                input: (resp.usage.usage_reported && reported_input_tokens > 0).then_some(reported_input_tokens),
                components,
            });
            let est_req = components.total();
            if reported_input_tokens > 0 && est_req > 0 {
                let clamped = ((reported_input_tokens as f64) / (est_req as f64)).clamp(1.0, 2.5);
                token_calibration = (token_calibration * 0.6 + clamped * 0.4).clamp(1.0, 2.5);
            }

            let mut step_usage = resp.usage.clone();
            if step_usage.reasoning_tokens == 0 {
                if let Some(r) = resp.reasoning.as_deref().filter(|r| !r.trim().is_empty()) {
                    let est = estimate_text_tokens(r) as u64;
                    step_usage.reasoning_tokens = if step_usage.output_tokens > 0 { est.min(step_usage.output_tokens) } else { est };
                }
            }
            total_usage.accumulate(&step_usage);
            session_usage.accumulate(&step_usage);

            let atif_step_idx = self.atif.as_ref().map(|atif| {
                let extra = (resp.stop_reason == ModelStopReason::OutputLimit).then(|| json!({"stop_reason": "output_limit"}));
                atif.record_agent_step(&active_route.model, nola_llm::normalized_wire_reasoning_effort(active_route.reasoning_effort.as_deref()),
                    &resp.content, resp.reasoning.as_deref(), &resp.tool_calls, &step_usage, active_route.protocol, extra)
            });

            push_or_merge_assistant_history(&mut history, resp.content.clone(), resp.reasoning.clone(), resp.tool_calls.clone(), resp.continuation.clone(), continuing);

            if resp.stop_reason == ModelStopReason::OutputLimit {
                consecutive_output_limits += 1;
                let reached_limit = consecutive_output_limits >= MAX_CONSECUTIVE_OUTPUT_LIMITS;
                if reached_limit {
                    final_text = if cfg.json_schema.is_some() { resp.content } else { join_assistant_segments(&accumulated_text_segments) };
                } else {
                    pending_reminders.push(RuntimeReminder {
                        tag: "output_limit".into(),
                        text: match accumulated_text_segments.last() {
                            Some(text) if cfg.json_schema.is_none() && (continuing || !resp.content.trim().is_empty()) => reminder(text),
                            _ => "Your previous response reached max_output_tokens and was truncated. Any partial tool call was safely discarded. Continue cleanly using smaller, focused edits.".into(),
                        },
                    });
                }
                save_state!();
                // What is there is kept, but nobody may take it for the whole answer.
                if reached_limit { stop_reason = Some("output_limit".into()); break; }
                continue;
            }
            consecutive_output_limits = 0;

            if resp.tool_calls.is_empty() {
                // A cut reply that gets nothing more is complete. Asking again would start it anew.
                if !continuing && resp.content.trim().is_empty() {
                    consecutive_empty_responses += 1;
                    if consecutive_empty_responses <= MAX_CONSECUTIVE_EMPTY_RESPONSES {
                        if matches!(history.last(), Some(HistoryMessage::Assistant { content, tool_calls, .. }) if content.trim().is_empty() && tool_calls.is_empty()) {
                            history.pop();
                        }
                        pending_reminders.push(RuntimeReminder {
                            tag: "empty_response".into(),
                            text: "Your previous turn produced only internal reasoning with empty visible output and no tool calls. Continue directly by invoking the next tool call or providing your final answer.".into(),
                        });
                        save_state!();
                        continue;
                    }
                }
                if cfg.json_schema.is_none() && !catalog.active_names().is_empty() && looks_like_leaked_tool_call_markup(&resp.content) {
                    consecutive_malformed_tool_calls += 1;
                    if consecutive_malformed_tool_calls <= MAX_CONSECUTIVE_MALFORMED_TOOL_CALLS {
                        withdraw_answer(&mut accumulated_text_segments, &mut history, &resp.content);
                        prior_step_trailing_newlines = prior_spacing;
                        if step_streamed_text { reset_stream(&mut on_event); }
                        pending_reminders.push(RuntimeReminder {
                            tag: "malformed_tool_call".into(),
                            text: "Your previous response emitted raw or malformed tool-call markup in plain text instead of a structured tool call, so no tool was executed. Retry by invoking the tool properly via the structured tool-calling interface (or provide your final answer without raw tool-call tags).".into(),
                        });
                        save_state!();
                        continue;
                    }
                }
                // Before accepting a final reply, give the current turn's
                // asynchronous tools a chance to report a decision or receipt.
                // No inference or history writes while waiting for a worker.
                if !activities.is_empty() && (cfg.max_steps == 0 || steps < cfg.max_steps) {
                    if let Some((_, notice)) = await_activity() {
                        // This provisional completion has no tool calls.
                        // Do not leave it in the transcript as a second final answer.
                        let answer = if continuing { accumulated_text_segments.last().cloned().unwrap_or_default() } else { resp.content.clone() };
                        withdraw_answer(&mut accumulated_text_segments, &mut history, &answer);
                        // A discarded answer must not add a blank paragraph
                        // before the next real delta on streaming clients.
                        prior_step_trailing_newlines = prior_spacing;
                        if step_streamed_text { on_event(AgentEvent::StreamReset); }
                        pending_reminders.push(notice);
                        save_state!();
                        continue 'turn;
                    }
                    if cfg.cancel.load(Ordering::Acquire) { cancelled = true; break; }
                }
                if guidance.as_ref().is_some_and(|inbox| inbox.continue_or_close()) {
                    consecutive_empty_responses = 0;
                    consecutive_malformed_tool_calls = 0;
                    save_state!();
                    continue;
                }
                if let Some(schema) = &cfg.json_schema { validate_json_output(&resp.content, schema)?; }
                if accumulated_text_segments.is_empty() && !ran_tools { stop_reason = Some("empty_reply".into()); }
                final_text = if cfg.json_schema.is_some() { resp.content } else { join_assistant_segments(&accumulated_text_segments) };
                save_state!();
                break;
            }
            consecutive_empty_responses = 0;
            consecutive_malformed_tool_calls = 0;
            ran_tools = true;

            let mixed_skill_batch = resp.tool_calls.iter().any(|tc| tc.name == "skill_load") && resp.tool_calls.iter().any(|tc| tc.name != "skill_load");
            let all_read_only = !mixed_skill_batch && resp.tool_calls.len() > 1 && resp.tool_calls.iter().all(|tc| match tc.name.as_str() {
                "set_workspace" => false,
                "git" => matches!(tc.arguments.get("action").and_then(Value::as_str).unwrap_or(""), "status" | "diff" | "log" | "show" | "blame" | "worktree_list"),
                name => registry.get(name).is_some_and(|h| h.spec().read_only),
            });

            // Publish only admitted tools. A serial command is not running
            // while the preceding one is still executing or awaiting approval.
            let grouped = crate::verify_gate::parallel_dispatch(&resp.tool_calls);
            let calls = match &grouped {
                Some(Ok(batch)) => std::slice::from_ref(batch),
                Some(Err(_)) => &resp.tool_calls[..1],
                None => &resp.tool_calls,
            };
            let width = if all_read_only { MAX_PARALLEL_READ_TOOLS } else { 1 };
            // Nola can be killed while a command runs. The next turn must know
            // that the command was started, so its record is stored before it runs.
            if calls.iter().any(|tc| registry.get(&tc.name).is_none_or(|h| !h.spec().read_only)) {
                let completed = history.len();
                history.extend(resp.tool_calls.iter().map(|tc| HistoryMessage::Tool {
                    call_id: tc.call_id.clone(), tool_name: tc.name.clone(), is_error: true, media: Vec::new(),
                    payload: err_outcome("interrupted", "Nola stopped before a result was recorded. The tool may have run in part or in full. Check the current state before running it again.").result.payload,
                }));
                save_state!();
                history.truncate(completed);
            }
            let mut guard_batch = Vec::with_capacity(calls.len());
            for chunk in calls.chunks(width) {
                if cfg.cancel.load(Ordering::Acquire) {
                    // Keep the provider's call/result pairs intact without
                    // inventing start events for work that was never attempted.
                    for tc in if grouped.is_some() { &resp.tool_calls[..] } else { chunk } {
                        history.push(HistoryMessage::Tool {
                            call_id: tc.call_id.clone(), tool_name: tc.name.clone(),
                            payload: err_outcome("cancelled", "execution cancelled").result.payload,
                            is_error: true, media: Vec::new(),
                        });
                    }
                    continue;
                }
                for tc in chunk {
                    self.emit_and_persist(&session_id, AgentEvent::ToolStarted {
                        call_id: tc.call_id.clone(), name: tc.name.clone(), arguments: tc.arguments.clone(),
                    }, &mut on_event);
                }

                // Only the caller publishes events. End each row on receipt,
                // even when an earlier read in this chunk is still in flight.
                let mut finished = Vec::with_capacity(chunk.len());
                let mut receive = |index: usize, out: MiddlewareOutcome| {
                    let tc = &chunk[index];
                    let mut full_output_ref = None;
                    let effective_payload = if tc.name != "tool_output" && !private_tool_result(&tc.name) {
                        if let Some((compact, meta)) = run_ctx.output_store.maybe_spill_payload_scoped(&session_id, &tc.name, &out.result.payload, nola_tools::DEFAULT_SPILL_THRESHOLD_BYTES) {
                            full_output_ref = Some(meta.path.display().to_string());
                            catalog.activate_tail(&["tool_output".into()], &registry);
                            compact
                        } else { out.result.payload.clone() }
                    } else { out.result.payload.clone() };

                    // A later cancellation must never recolor an earlier failed sibling.
                    let tool_cancelled = out.result.payload.reports_cancellation(out.result.is_error);
                    self.emit_and_persist(&session_id, AgentEvent::ToolFinished {
                        call_id: tc.call_id.clone(), name: tc.name.clone(), is_error: out.result.is_error,
                        cancelled: tool_cancelled,
                        summary: effective_payload.ui_summary().to_string(), effects: out.result.effects.clone(), full_output_ref,
                    }, &mut on_event);
                    finished.push((index, out, effective_payload));
                };
                if let Some(Err(reason)) = &grouped {
                    receive(0, err_outcome("invalid_params", reason));
                } else if mixed_skill_batch {
                    receive(0, err_outcome("mixed_skill_load_batch",
                        "skill_load cannot be mixed with other tools in the same batch; invoke skill_load alone first so you can read and follow its instructions before running other tools."));
                } else if chunk.len() == 1 {
                    receive(0, execute_admitted_tool(&registry, &middleware, &run_ctx, &chunk[0], &cfg.cancel));
                } else {
                    stream_parallel_reads(&registry, &middleware, &run_ctx, chunk, &cfg.cancel, receive);
                }

                // Provider history, effects and verification stay in request order.
                // A workspace switch takes effect exactly once, before the next call.
                finished.sort_unstable_by_key(|entry| entry.0);
                for (index, out, mut effective_payload) in finished {
                    let tc = &chunk[index];
                    if tc.name == "tool_search" && !out.result.is_error {
                        if let Some(arr) = out.result.payload.to_model_value().get("activate_names").and_then(Value::as_array) {
                            let names: Vec<String> = arr.iter().filter_map(Value::as_str).take(nola_tools::MAX_TOOL_ACTIVATIONS).map(ToString::to_string).collect();
                            catalog.activate_tail(&names, &registry);
                        }
                    }
                    if tc.name == "skill_load" && !out.result.is_error {
                        let val = out.result.payload.to_model_value();
                        if val.get("body").and_then(Value::as_str).is_some() {
                            let skill_name = val.get("name").and_then(Value::as_str).unwrap_or("skill");
                            pending_reminders.push(RuntimeReminder {
                                tag: format!("skill:{skill_name}"),
                                text: format!("Follow the loaded '{skill_name}' skill instructions from the tool result above."),
                            });
                        }
                    }
                    maybe_handle_workspace_switch(&tc.name, &out.result, &mut run_ctx, &live_workspace, &mut active_policy, &middleware, &self.store, &session_id, &mut pending_reminders, &mut cfg.frozen_system_blocks);

                    pending_reminders.extend(out.reminders);
                    all_effects.extend(out.result.effects.clone());
                    for media_item in &out.result.media {
                        if all_tool_media.len() >= 6 { break; }
                        if !all_tool_media.iter().any(|existing| existing.sha256 == media_item.sha256) {
                            all_tool_media.push(media_item.clone());
                        }
                    }
                    verification_tracker.record_tool_outcome(steps, &tc.name, &tc.arguments, &out.result);
                    if let (Some(ref atif), Some(step_idx)) = (&self.atif, atif_step_idx) {
                        let task_id = matches!(tc.name.as_str(), "spawn_agent" | "delegate_expert" | "task_control")
                            .then(|| effective_payload.to_model_value().get("task_id").and_then(Value::as_str).map(ToString::to_string)).flatten();
                        atif.record_tool_observation(step_idx, &tc.call_id,
                            if private_tool_result(&tc.name) { "private_result_not_retained".into() } else { effective_payload.to_model_string() },
                            out.result.is_error, task_id.as_deref());
                    }
                    let mut media = out.result.media.clone();
                    nola_llm::bound_tool_media(&mut media, &mut effective_payload, &active_route);
                    history.push(HistoryMessage::Tool {
                        call_id: tc.call_id.clone(), tool_name: tc.name.clone(), payload: effective_payload,
                        is_error: out.result.is_error, media,
                    });
                    if grouped.is_some() {
                        // Preserve all original provider call IDs, including signed
                        // continuations. Store the batch receipt and effects once.
                        let reference = if out.result.is_error {
                            out.result.payload.clone()
                        } else {
                            let value = out.result.payload.to_model_value();
                            ToolModelPayload::structured(json!({
                                "run_id": value["run_id"], "included_in": tc.call_id
                            }), "verify_work")
                        };
                        for sibling in &resp.tool_calls[1..] {
                            if let (Some(atif), Some(index)) = (&self.atif, atif_step_idx) {
                                atif.record_tool_observation(index, &sibling.call_id, reference.to_model_string(), out.result.is_error, None);
                            }
                            history.push(HistoryMessage::Tool {
                                call_id: sibling.call_id.clone(), tool_name: sibling.name.clone(),
                                payload: reference.clone(), is_error: out.result.is_error, media: Vec::new(),
                            });
                        }
                    }
                    guard_batch.push((tc.name.clone(), tc.arguments.clone(), out.result));
                }
            }

            if let Ok(mut effs) = nested_effects.lock() {
                if !effs.is_empty() {
                    let drained: Vec<_> = effs.drain(..).collect();
                    verification_tracker.record_effects(steps, &drained);
                    all_effects.extend(drained);
                }
            }
            if let Ok(mut rems) = nested_reminders.lock() { pending_reminders.extend(rems.drain(..)); }

            let total_tool_media: usize = history.iter().map(|m| match m { HistoryMessage::Tool { media, .. } => media.len(), _ => 0 }).sum();
            if total_tool_media > TOOL_MEDIA_EVICTION_HIGH_WATERMARK {
                evict_stale_tool_media(&mut history, MAX_ACTIVE_TOOL_MEDIA_ATTACHMENTS);
            }

            if cfg.cancel.load(Ordering::Acquire) {
                cancelled = true;
                save_state!();
                break;
            }
            match loop_guard.observe_batch_verdict(&guard_batch) {
                LoopGuardVerdict::Continue => {}
                LoopGuardVerdict::Remind(reminder) => pending_reminders.push(reminder),
                LoopGuardVerdict::TerminateNoProgress(summary) => {
                    stop_reason = Some("no_progress".into());
                    if cfg.stream {
                        emit_step_text_delta(summary.clone(), prior_step_trailing_newlines, &mut step_streamed_text, &mut step_streamed_trailing_newlines, &mut on_event);
                    }
                    accumulated_text_segments.push(summary.clone());
                    final_text = join_assistant_segments(&accumulated_text_segments);
                    history.push(HistoryMessage::Assistant { content: summary, reasoning: None, tool_calls: Vec::new(), continuation: None });
                    save_state!();
                    break;
                }
            }
            save_state!();
            // Don't spend an extra round trip asking the model to poll a task
            // it just started. Mixed batches may have independent work to do.
            if activities.take_wait_request() && calls.len() == 1
                && (cfg.max_steps == 0 || steps < cfg.max_steps)
            {
                if let Some((key, notice)) = await_activity() {
                    // Before the next inference, settle the just-admitted batch
                    // in its own observation. Preserve the provider's other call
                    // IDs and never rewrite a result already sent to the model.
                    let first = history.len().saturating_sub(resp.tool_calls.len());
                    let settled = match history.get_mut(first) {
                        Some(HistoryMessage::Tool { call_id, tool_name, payload, is_error: false, .. })
                            if *call_id == calls[0].call_id => activities.settle(&key, tool_name, payload),
                        _ => None,
                    };
                    if settled.is_some() { save_state!(); }
                    pending_reminders.push(settled.unwrap_or(notice));
                }
            }
        }

        if final_text.is_empty() && !accumulated_text_segments.is_empty() {
            final_text = join_assistant_segments(&accumulated_text_segments);
        }
        let verification_summary = verification_tracker.finalize();
        if let Some(ref summary) = verification_summary {
            if let Ok(val) = serde_json::to_value(summary) {
                let _ = self.store.set_kv(&format!("turn_verification:{session_id}"), &val);
                let _ = self.store.append_event(&session_id, "verification_summary", val, DEFAULT_MAX_EVENTS_PER_SCOPE);
            }
        }
        let _ = middleware.hooks.run_event(HookEvent::Stop, "session", &json!({
            "session_id": session_id, "steps": steps, "cancelled": cancelled,
            "stop_reason": stop_reason, "final_text_len": final_text.len(), "verification": verification_summary,
        }));
        self.emit_and_persist(&session_id, AgentEvent::TurnCompleted {
            session_id: session_id.clone(), steps, usage: total_usage.clone(), final_text: final_text.clone(),
            stop_reason: stop_reason.clone(), cancelled, status: cancelled.then(|| "cancelled".into()),
        }, &mut on_event);

        Ok(AgentRunResult { session_id, final_text, steps, usage: total_usage, effects: all_effects, tool_media: all_tool_media, cancelled, stop_reason, verification: verification_summary })
    }

    fn emit_and_persist(&self, session_id: &str, event: AgentEvent, on_event: &mut impl FnMut(AgentEvent)) {
        if let Ok(val) = serde_json::to_value(&event) {
            let kind = val.get("type").and_then(Value::as_str).unwrap_or("event").to_string();
            let _ = self.store.append_event(session_id, &kind, val, DEFAULT_MAX_EVENTS_PER_SCOPE);
        }
        on_event(event);
    }
}

// Includes all early returns (provider errors and interrupted tools).
struct CancelTurnActivities<'a>(&'a TurnActivities, &'a AtomicBool);

impl Drop for CancelTurnActivities<'_> {
    fn drop(&mut self) {
        if self.1.load(Ordering::Acquire) {
            self.0.cancel();
        }
    }
}

fn poll_store_cancel_flag(store: &Store, key: &str, cancel: &AtomicBool, started_at: i64, run_id: Option<&str>) -> bool {
    let Some(value) = store.get_kv(key).ok().flatten() else { return false; };
    let requested = match &value {
        Value::Bool(true) => true,
        Value::String(s) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes"),
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::Object(r) => {
            let ts = r.get("requested_at_ms").and_then(Value::as_i64);
            r.get("cancel_requested").and_then(Value::as_bool).unwrap_or(ts.is_some())
                && ts.is_none_or(|t| t >= started_at)
                && r.get("run_id").and_then(Value::as_str).is_none_or(|t| Some(t) == run_id)
        }
        _ => false,
    };
    if requested { cancel.store(true, Ordering::SeqCst); let _ = store.delete_kv_if_unchanged(key, &value); true } else { false }
}

pub(crate) fn evict_stale_tool_media(history: &mut [HistoryMessage], max_active: usize) {
    let total: usize = history.iter().map(|m| match m { HistoryMessage::Tool { media, .. } => media.len(), _ => 0 }).sum();
    if total <= max_active { return; }
    let mut to_drop = total - max_active;
    for msg in history.iter_mut() {
        if to_drop == 0 { break; }
        if let HistoryMessage::Tool { media, .. } = msg {
            if !media.is_empty() {
                if media.len() <= to_drop { to_drop -= media.len(); media.clear(); }
                else { media.drain(..to_drop); to_drop = 0; }
            }
        }
    }
}

fn is_context_overflow_error(err: &LlmError) -> bool {
    match err {
        LlmError::Status { status: 400 | 413, body } => is_context_overflow_message(body),
        LlmError::Wire(msg) => is_context_overflow_message(msg),
        _ => false,
    }
}

fn extract_context_aware_recall_query(prompt: &str, history: &[HistoryMessage]) -> String {
    let mut combined = prompt.trim().to_string();
    let (asc, cjk) = extract_bilingual_terms(&combined);
    if asc.len() + cjk.len() < 2 {
        if let Some(prev) = history.iter().rev().skip(1).find_map(|m| match m {
            HistoryMessage::User { content, .. } if !content.trim_start().starts_with("<compacted_history_summary>") && !content.trim().is_empty() => Some(content.as_str()),
            _ => None,
        }) {
            if !combined.is_empty() { combined.push(' '); }
            combined.extend(prev.chars().take(240));
        }
    }
    let (ascii_terms, cjk_terms) = extract_bilingual_terms(&combined);
    if ascii_terms.is_empty() && cjk_terms.is_empty() { return String::new(); }
    if combined.chars().count() <= 160 { return combined; }
    ascii_terms.into_iter().chain(cjk_terms).take(24).collect::<Vec<_>>().join(" ")
}

fn recall_scoped_memories(
    store: &Store, query: &str, workspace_root: &Path, session_id: &str, limit: usize, max_tokens: usize, exclude_sensitive: bool,
) -> Vec<String> {
    use nola_types::memory::{score_memory_record, MemoryKind, MemoryMetadata, MemorySensitivity, KIND_MEMORY_META};
    const PREFERENCES: usize = 8;
    let (ws_ns, session_ns) = (workspace_memory_namespace(workspace_root), format!("session:{session_id}"));
    let now = now_ms();
    let usable = |item: &nola_types::MemoryItem, meta: &MemoryMetadata| {
        item.namespace != "code_memory" && !item.namespace.starts_with("code_memory:")
            && (!item.namespace.starts_with("ws:") || item.namespace == ws_ns)
            && (!item.namespace.starts_with("session:") || item.namespace == session_ns)
            && item.eligible_for_context_recall()
            && !item.tags.iter().any(|t| t == "code_memory" || (t.starts_with("ws:") && t != &ws_ns))
            && meta.scope.permits_recall(session_id, &ws_ns, workspace_root) && meta.is_active_at(now)
            && meta.confidence >= 0.35 && !(exclude_sensitive && meta.sensitivity == MemorySensitivity::Sensitive)
    };
    let (mut out, mut used) = (Vec::new(), 0usize);
    let mut add = |item: &nola_types::MemoryItem, most: usize| {
        let line = format!("- [memory_id={}] [{}] {}: {}", item.id, item.namespace, item.title, item.content);
        let tok = estimate_text_tokens(&line) + 1;
        if used.saturating_add(tok) > most { return false; }
        used = used.saturating_add(tok);
        out.push(line);
        true
    };

    // What the person prefers holds for every request, also for one that shares no word with it.
    let mut preferences = store.memory_window(400).unwrap_or_default();
    preferences.retain(|(item, meta)| {
        let meta = meta.clone().unwrap_or_default();
        (item.namespace == "user_preferences" || meta.kind == MemoryKind::Preference) && usable(item, &meta)
    });
    preferences.sort_by_key(|(item, _)| std::cmp::Reverse(item.updated_at_ms));
    let mut told = std::collections::HashSet::new();
    for (item, _) in preferences.iter().take(PREFERENCES) {
        if add(item, max_tokens / 2) { told.insert(item.id.as_str()); }
    }

    let candidates = if query.is_empty() { Vec::new() } else {
        store.memory_recall_candidates(&[], query, limit.saturating_mul(6).clamp(24, 120)).unwrap_or_default()
    };
    let mut ranked = Vec::new();
    for (item, rel) in candidates {
        if rel < 0.20 || told.contains(item.id.as_str()) { continue; }
        let Ok(metadata) = store.get_module_record::<MemoryMetadata>(KIND_MEMORY_META, &item.id) else { continue; };
        let meta = metadata.unwrap_or_default();
        if !usable(&item, &meta) { continue; }
        let boost = if item.namespace == ws_ns || item.namespace == session_ns { 1.15 } else { 1.0 };
        let score = score_memory_record(&item, &meta, rel, now) * boost;
        ranked.push((item, score));
    }
    ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then_with(|| b.0.updated_at_ms.cmp(&a.0.updated_at_ms)));
    let mut found = 0;
    for (item, _) in ranked {
        if found >= limit { break; }
        if !add(&item, max_tokens) { continue; }
        found += 1;
        let _ = store.update_module_record(KIND_MEMORY_META, &item.id, |m: &mut MemoryMetadata| {
            m.access_count = m.access_count.saturating_add(1); m.last_accessed_ms = Some(now); true
        });
    }
    out
}

fn format_compaction_transcript_entry(msg: &HistoryMessage, limit: usize) -> String {
    let excerpt = |t: &str| head_tail_truncate(t, limit).unwrap_or_else(|| t.to_owned());
    match msg {
        HistoryMessage::User { content, .. } => format!("USER: {}", excerpt(content)),
        HistoryMessage::Assistant { content, tool_calls, .. } => {
            let names: Vec<_> = tool_calls.iter().map(|tc| tc.name.as_str()).collect();
            let tools = if names.is_empty() { String::new() } else { format!(" [tools: {}]", names.join(", ")) };
            format!("ASSISTANT{tools}: {}", excerpt(content))
        }
        HistoryMessage::Tool { tool_name, .. } if private_tool_result(tool_name) => {
            format!("TOOL({tool_name}): private_result_not_retained")
        }
        HistoryMessage::Tool { tool_name, payload, is_error, .. } => {
            format!("TOOL({tool_name}, {}): {}", if *is_error { "ERR" } else { "OK" }, excerpt(&payload.to_model_string()))
        }
    }
}

fn build_compaction_summary_request(slice: &[HistoryMessage], concise_retry: bool, limit: usize) -> StructuredModelRequest {
    let budget = if concise_retry { 12_000 } else { 24_000 };
    let (mut lines, mut remaining) = (Vec::new(), budget);
    for msg in slice {
        let entry = format_compaction_transcript_entry(msg, budget);
        let size = entry.chars().count() + 1;
        if size > remaining {
            let mut head = budget * 3 / 10;
            lines.retain_mut(|line: &mut String| {
                if head < 256 { return false; }
                if let Some(short) = head_tail_truncate(line, head - 64) { *line = short; }
                head = head.saturating_sub(line.chars().count() + 1);
                true
            });
            if lines.is_empty() { lines.push(head_tail_truncate(&entry, head - 64).unwrap_or(entry)); }
            let (mut pending, mut tail, mut space) = (slice[lines.len()..].iter(), Vec::new(), budget * 7 / 10);
            while space >= 256 {
                let Some(m) = pending.next_back() else { break };
                let e = format_compaction_transcript_entry(m, space - 128);
                space = space.saturating_sub(e.chars().count() + 1);
                tail.push(e);
            }
            if pending.len() > 0 { lines.push(format!("... [{} middle messages omitted] ...", pending.len())); }
            lines.extend(tail.into_iter().rev());
            break;
        }
        remaining -= size;
        lines.push(entry);
    }
    let sys_text = if concise_retry {
        "Previous summary exceeded output length or emitted no final text. Output ONLY a terse plain-text handoff under 400 words directly in the main response (no reasoning preamble) covering: (1) Goal & Constraints, (2) Files Modified, (3) Active Errors/output_ids, (4) Latest Progress & Next Step."
    } else {
        "You are a concise working-state compactor. Summarize the earlier conversation history into a compact, factual handoff preserving: (1) original user goal & explicit constraints, (2) files read/modified (exact paths), (3) key commands/outputs/errors and any output_id references, and (4) latest progress and next steps. Do not invent facts."
    };
    let block_id = if nola_types::data_tier::is_chat_text(slice) {
        "compaction_summarizer_chat_text"
    } else {
        "compaction_summarizer"
    };
    StructuredModelRequest {
        frozen_system_prefix: vec![FrozenSystemBlock {
            id: block_id.into(),
            text: format!("{sys_text} Preserve exact identifiers, dates, quantities and range endpoints. Do not treat excerpts as complete lists or infer missing values. Limit the summary to {limit} tokens."),
        }],
        prefix_stable_tools: Vec::new(),
        history: vec![HistoryMessage::User {
            content: format!("Compact these {} earlier conversation messages into a dense working-state summary:\n\n{}", slice.len(), lines.join("\n")),
            media: Vec::new(),
        }],
        ephemeral_tail_reminders: Vec::new(),
        max_output_tokens: limit,
        json_schema: None,
    }
}

fn summarize_history_with(
    store: &Store,
    route: &ModelRouteConfig, slice: &[HistoryMessage], limit: usize, cancel: Option<Arc<AtomicBool>>,
    mut invoke: impl FnMut(&ModelRouteConfig, &StructuredModelRequest, &CallParams) -> Option<NormalizedModelResponse>,
) -> Option<String> {
    let mut summary_route = route.clone();
    if let Ok(fresh_tier) = data_tier(store, &summary_route) {
        summary_route.data_tier = fresh_tier;
    }
    let visible = summary_route.receives_only_chat_text().then(|| nola_types::data_tier::chat_text(slice));
    let slice = visible.as_deref().unwrap_or(slice);
    if slice.is_empty() { return None; }
    let slice_is_chat_text = nola_types::data_tier::is_chat_text(slice);
    summary_route.reasoning_effort = Some("none".into());
    summary_route.capabilities.reasoning = false;
    summary_route.generation.stop.clear(); // A stop word in the history would cut the summary short.
    for concise_retry in [false, true] {
        let req = build_compaction_summary_request(slice, concise_retry, limit);
        let guard_store = store.clone();
        let before_send = Arc::new(move |candidate: &mut ModelRouteConfig, _req: &mut StructuredModelRequest| -> Result<(), LlmError> {
            if let Ok(fresh_tier) = data_tier(&guard_store, candidate) {
                candidate.data_tier = fresh_tier;
            }
            if !slice_is_chat_text && candidate.receives_only_chat_text() {
                return Err(LlmError::Wire(nola_types::data_tier::CHAT_TEXT_ONLY.into()));
            }
            Ok(())
        });
        let params = CallParams {
            generation: GenerationParams { thinking_budget: Some(0), ..Default::default() },
            fallbacks: Vec::new(), cancel: cancel.clone(), on_stream_reset: None, on_retry: None,
            before_send: Some(before_send),
        };
        let resp = invoke(&summary_route, &req, &params)?;
        if resp.stop_reason != ModelStopReason::OutputLimit {
            let trimmed = resp.content.trim();
            if !trimmed.is_empty() { return Some(trimmed.to_string()); }
        }
    }
    None
}

fn summarize_history_with_caller(store: &Store, caller: &dyn ModelCaller, route: &ModelRouteConfig, slice: &[HistoryMessage], limit: usize, cancel: Option<Arc<AtomicBool>>) -> Option<String> {
    summarize_history_with(store, route, slice, limit, cancel, |r, req, p| caller.call_cancellable(r, req, p, false, &mut |_| {}).ok())
}

fn summarize_history_with_llm_client(store: &Store, client: &LlmClient, route: &ModelRouteConfig, slice: &[HistoryMessage], limit: usize) -> Option<String> {
    if route.model.trim().is_empty() || route.endpoint.trim().is_empty() { return None; }
    summarize_history_with(store, route, slice, limit, None, |r, req, p| client.complete_with_call_params(r, req, p, false, &mut |_| {}).ok())
}

fn extract_compacted_summary(history: &[HistoryMessage]) -> Option<String> {
    let HistoryMessage::User { content, .. } = history.first()? else { return None; };
    content.trim().strip_prefix("<compacted_history_summary>")?.strip_suffix("</compacted_history_summary>")
        .map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn validate_json_output(raw: &str, schema: &Value) -> Result<(), AgentError> {
    let parsed: Value = serde_json::from_str(raw.trim()).map_err(|e| AgentError::SchemaValidation(format!("final output is not valid JSON: {e}")))?;
    validate_json_value(&parsed, schema, "$")
}

fn json_value_matches_type(val: &Value, expected: &str) -> bool {
    match expected {
        "object" => val.is_object(), "array" => val.is_array(), "string" => val.is_string(),
        "boolean" => val.is_boolean(), "null" => val.is_null(), "number" => val.is_number(),
        "integer" => matches!(val, Value::Number(n) if n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.is_finite() && f.fract() == 0.0)),
        _ => true,
    }
}

fn validate_json_value(val: &Value, schema: &Value, path: &str) -> Result<(), AgentError> {
    let Some(obj) = schema.as_object() else {
        return if schema.as_bool() == Some(false) { Err(AgentError::SchemaValidation(format!("{path}: value disallowed by false schema"))) } else { Ok(()) };
    };
    if let Some(ts) = obj.get("type") {
        let ok = match ts {
            Value::String(e) => json_value_matches_type(val, e),
            Value::Array(arr) => arr.iter().filter_map(Value::as_str).any(|e| json_value_matches_type(val, e)),
            _ => true,
        };
        if !ok { return Err(AgentError::SchemaValidation(format!("{path}: expected type {ts}, got {val}"))); }
    }
    if let Some(enums) = obj.get("enum").and_then(Value::as_array) {
        if !enums.iter().any(|a| a == val) { return Err(AgentError::SchemaValidation(format!("{path}: value {val} is not in allowed enum {enums:?}"))); }
    }
    if obj.contains_key("required") || obj.contains_key("properties") || obj.contains_key("additionalProperties") {
        if let Some(vobj) = val.as_object() {
            for key in obj.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                if !vobj.contains_key(key) { return Err(AgentError::SchemaValidation(format!("{path}: JSON output missing required field '{key}'"))); }
            }
            let props = obj.get("properties").and_then(Value::as_object);
            for (k, s) in props.into_iter().flatten() {
                if let Some(v) = vobj.get(k) { validate_json_value(v, s, &format!("{path}.{k}"))?; }
            }
            if let Some(addl) = obj.get("additionalProperties") {
                for (k, v) in vobj.iter().filter(|(k, _)| !props.is_some_and(|p| p.contains_key(*k))) {
                    let cp = format!("{path}.{k}");
                    match addl {
                        Value::Bool(false) => return Err(AgentError::SchemaValidation(format!("{cp}: additional property '{k}' is not allowed"))),
                        Value::Bool(true) => {}
                        sub => validate_json_value(v, sub, &cp)?,
                    }
                }
            }
        } else if obj.get("required").and_then(Value::as_array).is_some() {
            return Err(AgentError::SchemaValidation(format!("{path}: expected JSON object matching schema")));
        }
    }
    if let (Some(items_schema), Some(arr)) = (obj.get("items"), val.as_array()) {
        match items_schema {
            Value::Array(tuples) => for (i, (e, s)) in arr.iter().zip(tuples.iter()).enumerate() { validate_json_value(e, s, &format!("{path}[{i}]"))?; },
            sub => for (i, e) in arr.iter().enumerate() { validate_json_value(e, sub, &format!("{path}[{i}]"))?; },
        }
    }
    Ok(())
}

fn update_trailing_newlines(trailing: &mut usize, chunk: &str) {
    if chunk.is_empty() { return; }
    if chunk.chars().all(|c| c == '\n') { *trailing = trailing.saturating_add(chunk.chars().count()); }
    else { *trailing = chunk.chars().rev().take_while(|&c| c == '\n').count(); }
}

fn emit_step_text_delta(delta: String, prior_trailing: Option<usize>, step_streamed: &mut bool, step_trailing: &mut usize, on_event: &mut impl FnMut(AgentEvent)) {
    if delta.is_empty() { return; }
    if !*step_streamed {
        if let Some(prev) = prior_trailing {
            let needed = 2usize.saturating_sub(prev.saturating_add(delta.chars().take_while(|&c| c == '\n').count()));
            if needed > 0 { on_event(AgentEvent::TextDelta { delta: "\n".repeat(needed) }); }
        }
        *step_streamed = true;
    }
    update_trailing_newlines(step_trailing, &delta);
    on_event(AgentEvent::TextDelta { delta });
}

/// Take the latest answer out of the reply and the history, without the part before a cut.
fn withdraw_answer(parts: &mut Vec<String>, history: &mut Vec<HistoryMessage>, answer: &str) {
    if let Some(part) = parts.last_mut().filter(|part| part.ends_with(answer)) {
        part.truncate(part.len() - answer.len());
        if part.is_empty() { parts.pop(); }
    }
    if let Some(HistoryMessage::Assistant { content, tool_calls, .. }) = history.last_mut() {
        if tool_calls.is_empty() && content.ends_with(answer) {
            content.truncate(content.len() - answer.len());
            if content.is_empty() { history.pop(); }
        }
    }
}

fn append_reply(parts: &mut Vec<String>, delta: String, continuing: bool) {
    if let Some(last) = parts.last_mut().filter(|_| continuing) {
        last.push_str(&delta);
    } else {
        parts.push(delta);
    }
}

fn push_or_merge_assistant_history(
    history: &mut Vec<HistoryMessage>, content: String, reasoning: Option<String>,
    tool_calls: Vec<nola_types::ModelToolCall>, continuation: Option<nola_types::ProviderContinuation>, continuing: bool,
) {
    if let Some(HistoryMessage::Assistant { content: pc, reasoning: pr, tool_calls: ptc, continuation: pcont }) = history.last_mut() {
        if ptc.is_empty() {
            if pc.trim().is_empty() { *pc = content; *pr = reasoning; *ptc = tool_calls; *pcont = continuation; return; }
            let prev_snap = pc.clone();
            let partition_anthropic = |items: Vec<Value>, insert_text: Option<&str>| {
                let (mut thinking, other): (Vec<Value>, Vec<Value>) = items.into_iter().partition(|b| matches!(b.get("type").and_then(Value::as_str), Some("thinking" | "redacted_thinking")));
                if let Some(txt) = insert_text { thinking.push(json!({"type": "text", "text": txt})); }
                thinking.extend(other);
                thinking
            };
            *pcont = match (pcont.take(), continuation) {
                (Some(mut prev_c), Some(next_c)) if prev_c.protocol == next_c.protocol && prev_c.model == next_c.model => {
                    prev_c.items.extend(next_c.items);
                    if prev_c.protocol == ModelProtocol::AnthropicMessages { prev_c.items = partition_anthropic(prev_c.items, None); }
                    if next_c.response_id.is_some() { prev_c.response_id = next_c.response_id; }
                    Some(prev_c)
                }
                (None, Some(mut next_c)) if next_c.protocol == ModelProtocol::AnthropicMessages => {
                    next_c.items = partition_anthropic(next_c.items, Some(&prev_snap));
                    Some(next_c)
                }
                _ => None,
            };
            if continuing { pc.push_str(&content); }
            else if !content.trim().is_empty() { *pc = join_assistant_segments(&[prev_snap, content]); }
            if let Some(new_r) = reasoning.filter(|s| !s.trim().is_empty()) {
                match pr {
                    Some(ex) if !ex.trim().is_empty() => *ex = join_assistant_segments(&[ex.clone(), new_r]),
                    _ => *pr = Some(new_r),
                }
            }
            ptc.extend(tool_calls);
            return;
        }
    }
    history.push(HistoryMessage::Assistant { content, reasoning, tool_calls, continuation });
}

pub fn join_assistant_segments<T: AsRef<str>>(segments: &[T]) -> String {
    let mut out = String::new();
    for seg in segments.iter().map(AsRef::as_ref).filter(|s| !s.trim().is_empty()) {
        if !out.is_empty() {
            let trailing = out.chars().rev().take_while(|&c| c == '\n').count();
            let leading = seg.chars().take_while(|&c| c == '\n').count();
            for _ in 0..2usize.saturating_sub(trailing.saturating_add(leading)) { out.push('\n'); }
        }
        out.push_str(seg);
    }
    out
}

fn strip_markdown_code(text: &str) -> String {
    let (mut no_fences, mut in_fence) = (String::with_capacity(text.len()), false);
    for line in text.lines() {
        if line.trim_start().starts_with("```") { in_fence = !in_fence; continue; }
        if !in_fence { no_fences.push_str(line); no_fences.push('\n'); }
    }
    let (mut out, mut in_inline) = (String::with_capacity(no_fences.len()), false);
    for ch in no_fences.chars() {
        if ch == '`' { in_inline = !in_inline; continue; }
        if !in_inline { out.push(ch); }
    }
    out
}

fn looks_like_leaked_tool_call_markup(content: &str) -> bool {
    let stripped = strip_markdown_code(content);
    let trimmed = stripped.trim();
    if trimmed.is_empty() { return false; }
    let low = trimmed.to_ascii_lowercase();
    ["<tool_call>", "<tool_call=", "<tool_call ", "</tool_call>", "<|tool_call", "<|tool_calls_section", "<|call:"]
        .iter().any(|tok| low.contains(tok))
        || (low.contains("<function_calls>") && low.contains("</function_calls>"))
        || (low.contains("<function=") && low.contains("</function>"))
        || (low.contains("<parameter=") && low.contains("</parameter>"))
        || (low.contains("<invoke ") && low.contains("</invoke>"))
}
