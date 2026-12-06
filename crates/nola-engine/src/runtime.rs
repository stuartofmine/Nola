// SPDX-License-Identifier: Apache-2.0
//! Single Authoritative Rust Session, Tool & Interaction State Machine (`ConversationRuntime`).
//!
//! Converges duplicated client-side state machines (macOS `MacWorkspaceModel`, iOS `ChatManager`,
//! Android `ChatViewModel`, Web `Chat.svelte`, CLI/TUI, and internal `web_server`/`daemon`/`ffi`
//! adapters) onto one deterministic Rust source of truth:
//! - `InteractionHub`: per-conversation FIFO queues for `Approval`, `UserQuestion`, and
//!   `DeviceToolRequest` with strict `(conversation_id, request_id)` verification, expiration
//!   pruning, session-scoped grants, and atomic cancellation/deletion draining.
//! - `ConversationRuntime`: monotonic-revision `ConversationSnapshot` reducer driven by
//!   `AgentEvent`, guaranteeing clean `StreamReset`, partial-output preservation on errors,
//!   deterministic `Running -> Completed | Failed` tool transitions, and canonical `meta`
//!   encoding of reasoning + tool cards on turn completion.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

use nola_types::{now_ms, CanonicalError, TokenUsage};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::loop_runner::AgentEvent;

pub const RUNTIME_SNAPSHOT_SCHEMA_VERSION: u32 = 1;
const DEFAULT_INTERACTION_TTL_MS: i64 = 120_000;

/// Resolution outcome for a pending tool permission request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalResolution {
    AllowOnce,
    AllowSession,
    AllowAlways,
    Deny,
}

impl ApprovalResolution {
    pub fn from_allow_and_scope(allow: bool, scope: &str) -> Self {
        if !allow {
            Self::Deny
        } else if scope.eq_ignore_ascii_case("always")
            || scope.eq_ignore_ascii_case("allow_always")
        {
            Self::AllowAlways
        } else if scope.eq_ignore_ascii_case("session")
            || scope.eq_ignore_ascii_case("conversation")
        {
            Self::AllowSession
        } else {
            Self::AllowOnce
        }
    }

    pub fn is_allowed(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowSession | Self::AllowAlways)
    }
}

fn default_risk_level() -> String {
    "normal".to_string()
}

fn default_true() -> bool {
    true
}

/// Serializable, client-agnostic view of a pending human-in-the-loop interaction.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PendingInteractionView {
    Approval {
        request_id: String,
        conversation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        tool_name: String,
        target_key: String,
        reason: String,
        arguments: Value,
        #[serde(default = "default_risk_level")]
        risk_level: String,
        #[serde(default = "default_true")]
        allow_session_grant: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_preview: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suggested_prefix: Option<String>,
        created_at_ms: i64,
        expires_at_ms: i64,
    },
    UserQuestion {
        request_id: String,
        conversation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        question: String,
        options: Vec<String>,
        created_at_ms: i64,
        expires_at_ms: i64,
    },
    DeviceTool {
        request_id: String,
        conversation_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        run_id: Option<String>,
        tool_name: String,
        capability: String,
        arguments: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
        created_at_ms: i64,
        expires_at_ms: i64,
    },
}

impl PendingInteractionView {
    pub fn request_id(&self) -> &str {
        match self {
            Self::Approval { request_id, .. }
            | Self::UserQuestion { request_id, .. }
            | Self::DeviceTool { request_id, .. } => request_id,
        }
    }

    pub fn conversation_id(&self) -> &str {
        match self {
            Self::Approval {
                conversation_id, ..
            }
            | Self::UserQuestion {
                conversation_id, ..
            }
            | Self::DeviceTool {
                conversation_id, ..
            } => conversation_id,
        }
    }

    pub fn run_id(&self) -> Option<&str> {
        match self {
            Self::Approval { run_id, .. }
            | Self::UserQuestion { run_id, .. }
            | Self::DeviceTool { run_id, .. } => run_id.as_deref(),
        }
    }

    pub fn created_at_ms(&self) -> i64 {
        match self {
            Self::Approval { created_at_ms, .. }
            | Self::UserQuestion { created_at_ms, .. }
            | Self::DeviceTool { created_at_ms, .. } => *created_at_ms,
        }
    }

    pub fn expires_at_ms(&self) -> i64 {
        match self {
            Self::Approval { expires_at_ms, .. }
            | Self::UserQuestion { expires_at_ms, .. }
            | Self::DeviceTool { expires_at_ms, .. } => *expires_at_ms,
        }
    }
}

enum InteractionResponder {
    Approval {
        tool_name: String,
        target_key: String,
        tx: mpsc::Sender<bool>,
    },
    UserQuestion {
        tx: mpsc::Sender<Option<String>>,
    },
    DeviceTool {
        tx: mpsc::Sender<Value>,
    },
}

struct PendingInteractionRecord {
    view: PendingInteractionView,
    responder: InteractionResponder,
}

#[derive(Default)]
struct InteractionHubState {
    /// Per-conversation FIFO queues preserving exact arrival order.
    queues: BTreeMap<String, VecDeque<PendingInteractionRecord>>,
    /// Narrow session-scoped grants: `(conversation_id, tool_name, target_key)`.
    session_grants: HashSet<(String, String, String)>,
}

/// Unified, thread-safe, per-conversation FIFO hub for approvals, user questions,
/// and hybrid device-tool callbacks.
#[derive(Default)]
pub struct InteractionHub {
    state: Mutex<InteractionHubState>,
}

impl InteractionHub {
    pub fn new() -> Self {
        Self::default()
    }

    fn prune_expired_locked(state: &mut InteractionHubState, now: i64) {
        let mut empty_convs = Vec::new();
        for (conv_id, queue) in &mut state.queues {
            let mut kept = VecDeque::with_capacity(queue.len());
            while let Some(rec) = queue.pop_front() {
                if rec.view.expires_at_ms() <= now {
                    Self::notify_cancelled(rec.responder, "interaction_expired");
                } else {
                    kept.push_back(rec);
                }
            }
            *queue = kept;
            if queue.is_empty() {
                empty_convs.push(conv_id.clone());
            }
        }
        for conv_id in empty_convs {
            state.queues.remove(&conv_id);
        }
    }

    fn notify_cancelled(responder: InteractionResponder, reason: &str) {
        match responder {
            InteractionResponder::Approval { tx, .. } => {
                let _ = tx.send(false);
            }
            InteractionResponder::UserQuestion { tx } => {
                let _ = tx.send(None);
            }
            InteractionResponder::DeviceTool { tx } => {
                let _ = tx.send(json!({
                    "ok": false,
                    "error": reason,
                }));
            }
        }
    }

    pub fn has_session_grant(&self, conv_id: &str, tool_name: &str, target_key: &str) -> bool {
        self.state.lock().unwrap().session_grants.contains(&(
            conv_id.to_string(),
            tool_name.to_string(),
            target_key.to_string(),
        ))
    }

    pub fn grant_session(&self, conv_id: &str, tool_name: &str, target_key: &str) {
        self.state.lock().unwrap().session_grants.insert((
            conv_id.to_string(),
            tool_name.to_string(),
            target_key.to_string(),
        ));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_approval(
        &self,
        request_id: String,
        conversation_id: String,
        tool_name: String,
        target_key: String,
        reason: String,
        arguments: Value,
        expires_at_ms: i64,
    ) -> mpsc::Receiver<bool> {
        self.register_approval_for_run(
            request_id,
            conversation_id,
            None,
            tool_name,
            target_key,
            reason,
            arguments,
            expires_at_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_approval_for_run(
        &self,
        request_id: String,
        conversation_id: String,
        run_id: Option<String>,
        tool_name: String,
        target_key: String,
        reason: String,
        arguments: Value,
        expires_at_ms: i64,
    ) -> mpsc::Receiver<bool> {
        let (tx, rx) = mpsc::channel();
        let now = now_ms();
        let meta = crate::policy::classify_approval_metadata(&tool_name, &arguments, &reason);
        let mut arguments = arguments;
        nola_llm::PrivacyRedactor::redact_json_value(&mut arguments);
        let rec = PendingInteractionRecord {
            view: PendingInteractionView::Approval {
                request_id,
                conversation_id: conversation_id.clone(),
                run_id,
                tool_name: tool_name.clone(),
                target_key: target_key.clone(),
                reason,
                arguments,
                risk_level: meta.risk_level,
                allow_session_grant: meta.allow_session_grant,
                target_preview: meta.target_preview,
                suggested_prefix: meta.suggested_prefix,
                created_at_ms: now,
                expires_at_ms,
            },
            responder: InteractionResponder::Approval {
                tool_name,
                target_key,
                tx,
            },
        };
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        st.queues.entry(conversation_id).or_default().push_back(rec);
        rx
    }

    pub fn register_question(
        &self,
        request_id: String,
        conversation_id: String,
        question: String,
        options: Vec<String>,
        expires_at_ms: Option<i64>,
    ) -> mpsc::Receiver<Option<String>> {
        self.register_question_for_run(
            request_id,
            conversation_id,
            None,
            question,
            options,
            expires_at_ms,
        )
    }

    pub fn register_question_for_run(
        &self,
        request_id: String,
        conversation_id: String,
        run_id: Option<String>,
        question: String,
        options: Vec<String>,
        expires_at_ms: Option<i64>,
    ) -> mpsc::Receiver<Option<String>> {
        let (tx, rx) = mpsc::channel();
        let now = now_ms();
        let rec = PendingInteractionRecord {
            view: PendingInteractionView::UserQuestion {
                request_id,
                conversation_id: conversation_id.clone(),
                run_id,
                question,
                options,
                created_at_ms: now,
                expires_at_ms: expires_at_ms
                    .unwrap_or_else(|| now.saturating_add(DEFAULT_INTERACTION_TTL_MS)),
            },
            responder: InteractionResponder::UserQuestion { tx },
        };
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        st.queues.entry(conversation_id).or_default().push_back(rec);
        rx
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_device_tool(
        &self,
        request_id: String,
        conversation_id: String,
        tool_name: String,
        capability: String,
        arguments: Value,
        client_id: Option<String>,
        expires_at_ms: Option<i64>,
    ) -> mpsc::Receiver<Value> {
        self.register_device_tool_for_run(
            request_id,
            conversation_id,
            None,
            tool_name,
            capability,
            arguments,
            client_id,
            expires_at_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_device_tool_for_run(
        &self,
        request_id: String,
        conversation_id: String,
        run_id: Option<String>,
        tool_name: String,
        capability: String,
        arguments: Value,
        client_id: Option<String>,
        expires_at_ms: Option<i64>,
    ) -> mpsc::Receiver<Value> {
        let (tx, rx) = mpsc::channel();
        let now = now_ms();
        let rec = PendingInteractionRecord {
            view: PendingInteractionView::DeviceTool {
                request_id,
                conversation_id: conversation_id.clone(),
                run_id,
                tool_name,
                capability,
                arguments,
                client_id,
                created_at_ms: now,
                expires_at_ms: expires_at_ms
                    .unwrap_or_else(|| now.saturating_add(DEFAULT_INTERACTION_TTL_MS)),
            },
            responder: InteractionResponder::DeviceTool { tx },
        };
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        st.queues.entry(conversation_id).or_default().push_back(rec);
        rx
    }

    /// Remove a specific pending interaction (e.g. when a waiter times out or cancels locally).
    pub fn remove_interaction(&self, conversation_id: &str, request_id: &str) -> bool {
        let mut st = self.state.lock().unwrap();
        let Some(queue) = st.queues.get_mut(conversation_id) else {
            return false;
        };
        let Some(pos) = queue.iter().position(|r| r.view.request_id() == request_id) else {
            return false;
        };
        queue.remove(pos);
        if queue.is_empty() {
            st.queues.remove(conversation_id);
        }
        true
    }

    /// Inspect a pending approval without removing it so callers can persist `allow_always` rules
    /// after `resolve_approval` succeeds. Returns `(tool_name, arguments, allow_session_grant)`.
    pub fn peek_approval(
        &self,
        conversation_id: &str,
        request_id: &str,
    ) -> Option<(String, Value, bool)> {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        st.queues.get(conversation_id)?.iter().find_map(|rec| match &rec.view {
            PendingInteractionView::Approval {
                request_id: rid,
                tool_name,
                arguments,
                allow_session_grant,
                ..
            } if rid == request_id => {
                Some((tool_name.clone(), arguments.clone(), *allow_session_grant))
            }
            _ => None,
        })
    }

    /// Resolve an approval strictly matching BOTH `conversation_id` and `request_id`.
    pub fn resolve_approval(
        &self,
        conversation_id: &str,
        request_id: &str,
        resolution: ApprovalResolution,
    ) -> bool {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        let (tool_name, target_key, tx) = {
            Self::prune_expired_locked(&mut st, now);
            let Some(queue) = st.queues.get_mut(conversation_id) else {
                return false;
            };
            let Some(pos) = queue.iter().position(|r| {
                r.view.request_id() == request_id
                    && matches!(r.responder, InteractionResponder::Approval { .. })
            }) else {
                return false;
            };
            if matches!(
                resolution,
                ApprovalResolution::AllowSession | ApprovalResolution::AllowAlways
            ) && matches!(
                queue[pos].view,
                PendingInteractionView::Approval {
                    allow_session_grant: false,
                    ..
                }
            ) {
                return false;
            }
            let rec = queue.remove(pos).unwrap();
            if queue.is_empty() {
                st.queues.remove(conversation_id);
            }
            match rec.responder {
                InteractionResponder::Approval {
                    tool_name,
                    target_key,
                    tx,
                } => (tool_name, target_key, tx),
                _ => return false,
            }
        };
        if tx.send(resolution.is_allowed()).is_err() {
            return false;
        }
        if matches!(
            resolution,
            ApprovalResolution::AllowSession | ApprovalResolution::AllowAlways
        ) {
            st.session_grants.insert((
                conversation_id.to_owned(),
                tool_name.clone(),
                target_key.clone(),
            ));
            // Also drain & auto-approve any other queued parallel approvals in the same
            // conversation with matching `(tool_name, target_key)` and `allow_session_grant == true`.
            let mut matching_txs = Vec::new();
            if let Some(queue) = st.queues.get_mut(conversation_id) {
                let mut kept = VecDeque::with_capacity(queue.len());
                while let Some(rec) = queue.pop_front() {
                    let matches_grant = matches!(
                        &rec.view,
                        PendingInteractionView::Approval {
                            allow_session_grant: true,
                            tool_name: ref tn,
                            target_key: ref tk,
                            ..
                        } if tn == &tool_name && tk == &target_key
                    );
                    if matches_grant {
                        if let InteractionResponder::Approval { tx: peer_tx, .. } = rec.responder {
                            matching_txs.push(peer_tx);
                        }
                    } else {
                        kept.push_back(rec);
                    }
                }
                *queue = kept;
                if queue.is_empty() {
                    st.queues.remove(conversation_id);
                }
            }
            drop(st);
            for peer_tx in matching_txs {
                let _ = peer_tx.send(true);
            }
        }
        true
    }

    /// Approve and unblock ALL currently queued pending approval requests for `conversation_id`
    /// (e.g. when the user switches the conversation permission profile to `allow_all` mid-turn).
    /// Non-approval interactions (user questions, device tools) are left untouched.
    pub fn approve_all_pending(&self, conversation_id: &str) -> usize {
        let now = now_ms();
        let approved_txs = {
            let mut st = self.state.lock().unwrap();
            Self::prune_expired_locked(&mut st, now);
            let mut txs = Vec::new();
            if let Some(queue) = st.queues.get_mut(conversation_id) {
                let mut kept = VecDeque::with_capacity(queue.len());
                while let Some(rec) = queue.pop_front() {
                    if matches!(rec.responder, InteractionResponder::Approval { .. }) {
                        if let InteractionResponder::Approval { tx, .. } = rec.responder {
                            txs.push(tx);
                        }
                    } else {
                        kept.push_back(rec);
                    }
                }
                *queue = kept;
                if queue.is_empty() {
                    st.queues.remove(conversation_id);
                }
            }
            txs
        };
        let count = approved_txs.len();
        for tx in approved_txs {
            let _ = tx.send(true);
        }
        count
    }

    /// Resolve a user question strictly matching `request_id` (and optional `conversation_id`).
    pub fn resolve_question(
        &self,
        conversation_id: Option<&str>,
        request_id: &str,
        answer: Option<String>,
    ) -> bool {
        let now = now_ms();
        let tx = {
            let mut st = self.state.lock().unwrap();
            Self::prune_expired_locked(&mut st, now);
            let target_conv = match conversation_id {
                Some(cid) => Some(cid.to_string()),
                None => st
                    .queues
                    .iter()
                    .find(|(_, q)| {
                        q.iter().any(|r| {
                            r.view.request_id() == request_id
                                && matches!(r.responder, InteractionResponder::UserQuestion { .. })
                        })
                    })
                    .map(|(cid, _)| cid.clone()),
            };
            let Some(cid) = target_conv else {
                return false;
            };
            let Some(queue) = st.queues.get_mut(&cid) else {
                return false;
            };
            let Some(pos) = queue.iter().position(|r| {
                r.view.request_id() == request_id
                    && matches!(r.responder, InteractionResponder::UserQuestion { .. })
            }) else {
                return false;
            };
            let rec = queue.remove(pos).unwrap();
            if queue.is_empty() {
                st.queues.remove(&cid);
            }
            match rec.responder {
                InteractionResponder::UserQuestion { tx } => tx,
                _ => return false,
            }
        };
        tx.send(answer).is_ok()
    }

    /// Resolve a device-tool request strictly matching `request_id` (and optional `conversation_id`).
    pub fn resolve_device_tool(
        &self,
        conversation_id: Option<&str>,
        request_id: &str,
        payload: Value,
    ) -> bool {
        let now = now_ms();
        let tx = {
            let mut st = self.state.lock().unwrap();
            Self::prune_expired_locked(&mut st, now);
            let target_conv = match conversation_id {
                Some(cid) => Some(cid.to_string()),
                None => st
                    .queues
                    .iter()
                    .find(|(_, q)| {
                        q.iter().any(|r| {
                            r.view.request_id() == request_id
                                && matches!(r.responder, InteractionResponder::DeviceTool { .. })
                        })
                    })
                    .map(|(cid, _)| cid.clone()),
            };
            let Some(cid) = target_conv else {
                return false;
            };
            let Some(queue) = st.queues.get_mut(&cid) else {
                return false;
            };
            let Some(pos) = queue.iter().position(|r| {
                r.view.request_id() == request_id
                    && matches!(r.responder, InteractionResponder::DeviceTool { .. })
            }) else {
                return false;
            };
            let rec = queue.remove(pos).unwrap();
            if queue.is_empty() {
                st.queues.remove(&cid);
            }
            match rec.responder {
                InteractionResponder::DeviceTool { tx } => tx,
                _ => return false,
            }
        };
        tx.send(payload).is_ok()
    }

    /// Cancel & unblock pending interactions for `conversation_id`.
    /// When `run_id` is `Some(target)`, ONLY interactions whose `run_id` matches `Some(target)`
    /// are cancelled (preserving pending interactions belonging to still-running background
    /// subagents whose `run_id` is `None` or a different child run ID).
    /// When `run_id` is `None`, ALL pending interactions for `conversation_id` are cancelled.
    pub fn cancel_conversation_for_run(
        &self,
        conversation_id: &str,
        run_id: Option<&str>,
        clear_grants: bool,
    ) -> usize {
        let drained = {
            let mut st = self.state.lock().unwrap();
            if clear_grants {
                st.session_grants.retain(|(cid, _, _)| cid != conversation_id);
            }
            match run_id {
                None => st.queues.remove(conversation_id).unwrap_or_default(),
                Some(target_run_id) => {
                    let mut cancelled = VecDeque::new();
                    if let Some(queue) = st.queues.get_mut(conversation_id) {
                        let mut kept = VecDeque::with_capacity(queue.len());
                        while let Some(rec) = queue.pop_front() {
                            if rec.view.run_id() == Some(target_run_id) {
                                cancelled.push_back(rec);
                            } else {
                                kept.push_back(rec);
                            }
                        }
                        *queue = kept;
                        if queue.is_empty() {
                            st.queues.remove(conversation_id);
                        }
                    }
                    cancelled
                }
            }
        };
        let count = drained.len();
        for rec in drained {
            Self::notify_cancelled(rec.responder, "conversation_cancelled");
        }
        count
    }

    /// Cancel & unblock ALL pending interactions for `conversation_id` (e.g. on Stop or Delete).
    pub fn cancel_conversation(&self, conversation_id: &str, clear_grants: bool) -> usize {
        self.cancel_conversation_for_run(conversation_id, None, clear_grants)
    }

    /// Ordered FIFO snapshot of all active pending interactions for `conversation_id`.
    pub fn pending_for_conversation(&self, conversation_id: &str) -> Vec<PendingInteractionView> {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        st.queues
            .get(conversation_id)
            .map(|q| q.iter().map(|r| r.view.clone()).collect())
            .unwrap_or_default()
    }

    /// Ordered snapshot of all active pending interactions across all conversations
    /// (preserving FIFO arrival order by `created_at_ms`).
    pub fn all_pending(&self) -> Vec<PendingInteractionView> {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        let mut out: Vec<PendingInteractionView> = st
            .queues
            .values()
            .flat_map(|q| q.iter().map(|r| r.view.clone()))
            .collect();
        out.sort_by_key(|v| v.created_at_ms());
        out
    }

    pub fn conversation_needs_response(&self, conversation_id: &str) -> bool {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        st.queues
            .get(conversation_id)
            .is_some_and(|q| !q.is_empty())
    }

    pub fn any_needs_response(&self) -> bool {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        !st.queues.is_empty()
    }
}

// ============================================================================
// Phase 2: Deterministic Conversation & Tool Execution State Machine
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConversationPhase {
    Idle,
    Running,
    WaitingInteraction,
    Cancelling,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallStatus {
    Running,
    Completed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub call_id: String,
    pub name: String,
    pub arguments: Value,
    pub status: ToolCallStatus,
    pub is_error: bool,
    pub summary: String,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<i64>,
}

impl ToolCallRecord {
    /// Canonical compact tool summary shape persisted in `chat_assistant` events.
    pub fn to_legacy_web_json(&self) -> Value {
        let mut record = json!({
            "callId": self.call_id,
            "name": self.name,
            "arguments": self.arguments,
            "status": self.status,
            "summary": self.summary
        });
        if self.status != ToolCallStatus::Running {
            record["ok"] = json!(self.status == ToolCallStatus::Completed && !self.is_error);
        }
        record
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveTurnSnapshot {
    pub run_id: String,
    pub model: String,
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCallRecord>,
    pub ui_surfaces: Vec<Value>,
    pub expert_replies: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_notice: Option<String>,
    pub usage: TokenUsage,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

fn default_permission_profile() -> String {
    "workspace_auto".to_string()
}

/// Persisted + live control plane state for a conversation (drafts, permission profile,
/// plan mode, projection cursor, and per-conversation model overrides).
/// Converging this into Rust eliminates divergent client-local draft/mode state across
/// Web, macOS, iOS, Android, and CLI/TUI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationControlState {
    #[serde(default)]
    pub draft_text: String,
    #[serde(default)]
    pub draft_attachments: Vec<Value>,
    #[serde(default)]
    pub draft_experts: Vec<Value>,
    #[serde(default = "default_permission_profile")]
    pub permission_profile: String,
    #[serde(default)]
    pub plan_mode: bool,
    #[serde(default)]
    pub projection_cursor: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_override: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

impl Default for ConversationControlState {
    fn default() -> Self {
        Self {
            draft_text: String::new(),
            draft_attachments: Vec::new(),
            draft_experts: Vec::new(),
            permission_profile: default_permission_profile(),
            plan_mode: false,
            projection_cursor: 0,
            model_override: None,
            reasoning_effort: None,
            updated_at_ms: 0,
        }
    }
}

/// Compact, client-agnostic summary of a background task (subagent, shell job, or PTY)
/// attached to a conversation snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTaskSummary {
    pub id: String,
    pub title: String,
    pub role: String,
    pub status: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tool: Option<String>,
    #[serde(default)]
    pub steps: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub child_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

/// Complete, client-agnostic snapshot of a conversation's live execution state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationSnapshot {
    pub schema_version: u32,
    pub conversation_id: String,
    pub revision: u64,
    pub phase: ConversationPhase,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_turn: Option<LiveTurnSnapshot>,
    pub pending_interactions: Vec<PendingInteractionView>,
    #[serde(default)]
    pub control: ConversationControlState,
    #[serde(default)]
    pub background_tasks: Vec<BackgroundTaskSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error_detail: Option<CanonicalError>,
    pub updated_at_ms: i64,
}

/// Deterministic artifact produced when a turn completes, fails, or is cancelled,
/// ensuring reasoning blocks, tool call cards, and partial streamed text are NEVER lost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletedTurnArtifact {
    pub run_id: String,
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCallRecord>,
    pub ui_surfaces: Vec<Value>,
    pub expert_replies: Vec<Value>,
    pub usage: TokenUsage,
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl CompletedTurnArtifact {
    /// Canonical JSON `meta` block preserving reasoning + tool calls for message persistence
    /// across Web, macOS, iOS, Android, and CLI/TUI.
    pub fn to_canonical_meta(&self) -> Value {
        let mut obj = serde_json::Map::new();
        if !self.reasoning.trim().is_empty() {
            obj.insert("reasoning".into(), Value::String(self.reasoning.clone()));
            obj.insert("thinking".into(), Value::String(self.reasoning.clone()));
        }
        if !self.tool_calls.is_empty() {
            obj.insert("tool_calls".into(), json!(self.tool_calls));
        }
        if !self.ui_surfaces.is_empty() {
            obj.insert("ui_surfaces".into(), Value::Array(self.ui_surfaces.clone()));
        }
        if !self.expert_replies.is_empty() {
            obj.insert(
                "expert_replies".into(),
                Value::Array(self.expert_replies.clone()),
            );
        }
        if self.cancelled {
            obj.insert("cancelled".into(), Value::Bool(true));
        }
        if let Some(ref err) = self.error {
            obj.insert("error".into(), Value::String(err.clone()));
        }
        Value::Object(obj)
    }
}

struct ConversationEntry {
    revision: u64,
    phase: ConversationPhase,
    active_run_id: Option<String>,
    cancel_flag: Option<Arc<AtomicBool>>,
    live_turn: Option<LiveTurnSnapshot>,
    committed_text_len: usize,
    committed_reasoning_len: usize,
    control: ConversationControlState,
    last_error: Option<String>,
    last_error_detail: Option<CanonicalError>,
    updated_at_ms: i64,
}

impl ConversationEntry {
    fn new() -> Self {
        Self {
            revision: 0,
            phase: ConversationPhase::Idle,
            active_run_id: None,
            cancel_flag: None,
            live_turn: None,
            committed_text_len: 0,
            committed_reasoning_len: 0,
            control: ConversationControlState::default(),
            last_error: None,
            last_error_detail: None,
            updated_at_ms: now_ms(),
        }
    }

    fn touch(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.updated_at_ms = now_ms();
    }
}

/// Process-wide authoritative runtime managing conversation lifecycles, tool states,
/// stream resets, and pending interactions.
pub struct ConversationRuntime {
    interactions: Arc<InteractionHub>,
    conversations: Mutex<BTreeMap<String, ConversationEntry>>,
}

impl Default for ConversationRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl ConversationRuntime {
    pub fn new() -> Self {
        Self {
            interactions: Arc::new(InteractionHub::new()),
            conversations: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn interactions(&self) -> Arc<InteractionHub> {
        Arc::clone(&self.interactions)
    }

    /// Start a new turn on `conversation_id`, binding a cooperative cancellation flag.
    pub fn begin_turn(
        &self,
        conversation_id: &str,
        run_id: String,
        model: String,
        cancel_flag: Arc<AtomicBool>,
    ) -> u64 {
        let now = now_ms();
        let mut map = self.conversations.lock().unwrap();
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(ConversationEntry::new);
        entry.phase = ConversationPhase::Running;
        entry.active_run_id = Some(run_id.clone());
        entry.cancel_flag = Some(cancel_flag);
        entry.last_error = None;
        entry.last_error_detail = None;
        entry.committed_text_len = 0;
        entry.committed_reasoning_len = 0;
        entry.live_turn = Some(LiveTurnSnapshot {
            run_id,
            model,
            text: String::new(),
            reasoning: String::new(),
            tool_calls: Vec::new(),
            ui_surfaces: Vec::new(),
            expert_replies: Vec::new(),
            compaction_notice: None,
            usage: TokenUsage::default(),
            started_at_ms: now,
            updated_at_ms: now,
        });
        entry.touch();
        entry.revision
    }

    /// Deterministically reduce an `AgentEvent` into the conversation's live state.
    pub fn apply_event(&self, conversation_id: &str, event: &AgentEvent) -> u64 {
        let now = now_ms();
        let mut map = self.conversations.lock().unwrap();
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(ConversationEntry::new);
        match event {
            AgentEvent::SessionStarted { model, .. } => {
                if let Some(ref mut turn) = entry.live_turn {
                    if !model.is_empty() {
                        turn.model = model.clone();
                    }
                    turn.updated_at_ms = now;
                }
                if entry.phase == ConversationPhase::Idle {
                    entry.phase = ConversationPhase::Running;
                }
            }
            AgentEvent::StreamReset => {
                // Atomically discard only the current uncommitted step's partial
                // streamed text/reasoning so retries/fallbacks never duplicate output
                // while preserving already-committed pre-tool text/reasoning.
                if let Some(ref mut turn) = entry.live_turn {
                    let keep_text = entry.committed_text_len.min(turn.text.len());
                    let keep_reasoning = entry.committed_reasoning_len.min(turn.reasoning.len());
                    turn.text.truncate(keep_text);
                    turn.reasoning.truncate(keep_reasoning);
                    turn.updated_at_ms = now;
                }
            }
            AgentEvent::TextDelta { delta } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.text.push_str(delta);
                    turn.updated_at_ms = now;
                }
            }
            AgentEvent::ReasoningDelta { delta } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.reasoning.push_str(delta);
                    turn.updated_at_ms = now;
                }
            }
            AgentEvent::ToolStarted {
                call_id,
                name,
                arguments,
            } => {
                if let Some(ref mut turn) = entry.live_turn {
                    if let Some(existing) = turn.tool_calls.iter_mut().find(|t| t.call_id == *call_id)
                    {
                        // A replayed start can fill missing arguments but cannot reopen a
                        // terminal call or commit text from the subsequent model step.
                        if existing.arguments.is_null() {
                            existing.arguments = arguments.clone();
                            entry.touch();
                        }
                        return entry.revision;
                    } else {
                        turn.tool_calls.push(ToolCallRecord {
                            call_id: call_id.clone(),
                            name: name.clone(),
                            arguments: arguments.clone(),
                            status: ToolCallStatus::Running,
                            is_error: false,
                            summary: String::new(),
                            started_at_ms: now,
                            finished_at_ms: None,
                        });
                    }
                    entry.committed_text_len = turn.text.len();
                    entry.committed_reasoning_len = turn.reasoning.len();
                    turn.updated_at_ms = now;
                }
            }
            AgentEvent::ToolFinished {
                call_id,
                name,
                is_error,
                summary,
                ..
            } => {
                if let Some(ref mut turn) = entry.live_turn {
                    let status = if *is_error {
                        ToolCallStatus::Failed
                    } else {
                        ToolCallStatus::Completed
                    };
                    if let Some(existing) = turn.tool_calls.iter_mut().find(|t| t.call_id == *call_id)
                    {
                        if existing.status != ToolCallStatus::Running {
                            return entry.revision;
                        }
                        existing.status = status;
                        existing.is_error = *is_error;
                        existing.summary = summary.clone();
                        existing.finished_at_ms = Some(now);
                    } else {
                        turn.tool_calls.push(ToolCallRecord {
                            call_id: call_id.clone(),
                            name: name.clone(),
                            arguments: Value::Null,
                            status,
                            is_error: *is_error,
                            summary: summary.clone(),
                            started_at_ms: now,
                            finished_at_ms: Some(now),
                        });
                    }
                    entry.committed_text_len = turn.text.len();
                    entry.committed_reasoning_len = turn.reasoning.len();
                    turn.updated_at_ms = now;
                }
            }
            AgentEvent::Compacted {
                tokens_before,
                tokens_after,
                ..
            } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.compaction_notice = Some(format!(
                        "Context compacted: {tokens_before} -> {tokens_after} tokens"
                    ));
                    turn.updated_at_ms = now;
                }
            }
            AgentEvent::TurnCompleted { usage, .. } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.usage = usage.clone();
                    turn.updated_at_ms = now;
                }
            }
        }
        entry.touch();
        entry.revision
    }

    pub fn record_ui_surface(&self, conversation_id: &str, surface: Value) -> u64 {
        let mut map = self.conversations.lock().unwrap();
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(ConversationEntry::new);
        if let Some(ref mut turn) = entry.live_turn {
            if let Some(sid) = surface
                .pointer("/identity/surface_id")
                .and_then(|v| v.as_str())
            {
                turn.ui_surfaces.retain(|existing| {
                    existing
                        .pointer("/identity/surface_id")
                        .and_then(|v| v.as_str())
                        != Some(sid)
                });
            }
            turn.ui_surfaces.push(surface);
            turn.updated_at_ms = now_ms();
        }
        entry.touch();
        entry.revision
    }

    pub fn record_expert_reply(&self, conversation_id: &str, reply: Value) -> u64 {
        let mut map = self.conversations.lock().unwrap();
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(ConversationEntry::new);
        if let Some(ref mut turn) = entry.live_turn {
            turn.expert_replies.push(reply);
            turn.updated_at_ms = now_ms();
        }
        entry.touch();
        entry.revision
    }

    /// Request cooperative cancellation for `conversation_id`, immediately unblocking
    /// any pending approvals/questions/device-tool waits.
    pub fn request_cancel(&self, conversation_id: &str) -> bool {
        let flag = {
            let mut map = self.conversations.lock().unwrap();
            if let Some(entry) = map.get_mut(conversation_id) {
                if matches!(
                    entry.phase,
                    ConversationPhase::Running | ConversationPhase::WaitingInteraction
                ) {
                    entry.phase = ConversationPhase::Cancelling;
                    entry.touch();
                }
                entry.cancel_flag.clone()
            } else {
                None
            }
        };
        // Set the cooperative cancel flag BEFORE unblocking waiting interactions so
        // woken worker threads never observe `cancel_flag == false`.
        let flag_set = if let Some(f) = flag {
            f.store(true, Ordering::SeqCst);
            true
        } else {
            false
        };
        let unblocked = self.interactions.cancel_conversation(conversation_id, false);
        flag_set || unblocked > 0
    }

    /// Finalize a completed turn cleanly, preserving reasoning + tool calls in `CompletedTurnArtifact`
    /// and guaranteeing NO tool call remains stuck in `Running`.
    pub fn finish_turn_ok(
        &self,
        conversation_id: &str,
        final_text: &str,
        usage: TokenUsage,
        cancelled: bool,
    ) -> Option<CompletedTurnArtifact> {
        let now = now_ms();
        let artifact = {
            let mut map = self.conversations.lock().unwrap();
            let entry = map.get_mut(conversation_id)?;
            let mut turn = entry.live_turn.take()?;
            for tc in &mut turn.tool_calls {
                if tc.status == ToolCallStatus::Running {
                    tc.status = if cancelled {
                        ToolCallStatus::Failed
                    } else {
                        ToolCallStatus::Completed
                    };
                    tc.is_error = cancelled;
                    tc.finished_at_ms = Some(now);
                }
            }
            let text = if !final_text.is_empty() {
                final_text.to_string()
            } else {
                turn.text
            };
            entry.phase = ConversationPhase::Idle;
            entry.active_run_id = None;
            entry.cancel_flag = None;
            entry.last_error = None;
            entry.last_error_detail = None;
            entry.touch();
            CompletedTurnArtifact {
                run_id: turn.run_id,
                text,
                reasoning: turn.reasoning,
                tool_calls: turn.tool_calls,
                ui_surfaces: turn.ui_surfaces,
                expert_replies: turn.expert_replies,
                usage,
                cancelled,
                error: None,
            }
        };
        // Only cancel pending interactions belonging to the finishing turn's `run_id`,
        // preserving pending approvals from still-running background subagents.
        self.interactions
            .cancel_conversation_for_run(conversation_id, Some(&artifact.run_id), false);
        Some(artifact)
    }

    /// Finalize a failed turn while preserving all already-streamed partial text/reasoning
    /// and marking any still-running tool calls as `Failed` (never leaving spinners stuck!).
    pub fn finish_turn_error(
        &self,
        conversation_id: &str,
        error_message: String,
    ) -> Option<CompletedTurnArtifact> {
        self.finish_turn_error_canonical(
            conversation_id,
            CanonicalError::from_code("turn_failed", error_message),
        )
    }

    /// Finalize a failed turn with a structured `CanonicalError`, preserving `last_error`
    /// for backward compatibility alongside `last_error_detail`.
    pub fn finish_turn_error_canonical(
        &self,
        conversation_id: &str,
        error: CanonicalError,
    ) -> Option<CompletedTurnArtifact> {
        let now = now_ms();
        let error_message = error.user_message.clone();
        let artifact = {
            let mut map = self.conversations.lock().unwrap();
            let entry = map.get_mut(conversation_id)?;
            let mut turn = entry.live_turn.take()?;
            for tc in &mut turn.tool_calls {
                if tc.status == ToolCallStatus::Running {
                    tc.status = ToolCallStatus::Failed;
                    tc.is_error = true;
                    if tc.summary.is_empty() {
                        tc.summary = "interrupted by turn error".into();
                    }
                    tc.finished_at_ms = Some(now);
                }
            }
            entry.phase = ConversationPhase::Failed;
            entry.active_run_id = None;
            entry.cancel_flag = None;
            entry.last_error = Some(error_message.clone());
            entry.last_error_detail = Some(error);
            entry.touch();
            CompletedTurnArtifact {
                run_id: turn.run_id,
                text: turn.text,
                reasoning: turn.reasoning,
                tool_calls: turn.tool_calls,
                ui_surfaces: turn.ui_surfaces,
                expert_replies: turn.expert_replies,
                usage: turn.usage,
                cancelled: false,
                error: Some(error_message),
            }
        };
        // Only cancel pending interactions belonging to the failing turn's `run_id`,
        // preserving pending approvals from still-running background subagents.
        self.interactions
            .cancel_conversation_for_run(conversation_id, Some(&artifact.run_id), false);
        Some(artifact)
    }

    /// Delete all runtime state, cancel any active run, and drain/unblock all pending
    /// interactions + session grants for `conversation_id`.
    pub fn delete_conversation(&self, conversation_id: &str) {
        let flag = {
            let mut map = self.conversations.lock().unwrap();
            map.remove(conversation_id).and_then(|e| e.cancel_flag)
        };
        if let Some(f) = flag {
            f.store(true, Ordering::SeqCst);
        }
        self.interactions.cancel_conversation(conversation_id, true);
    }

    /// Replace the control plane state for `conversation_id` and bump revision if it changed.
    pub fn set_control_state(
        &self,
        conversation_id: &str,
        mut control: ConversationControlState,
    ) -> u64 {
        let mut map = self.conversations.lock().unwrap();
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(ConversationEntry::new);
        if control.updated_at_ms == 0 {
            control.updated_at_ms = now_ms();
        }
        if entry.control != control {
            entry.control = control;
            entry.touch();
        }
        entry.revision
    }

    /// Mutate the control plane state in place and bump revision.
    pub fn update_control_state<F>(
        &self,
        conversation_id: &str,
        f: F,
    ) -> (u64, ConversationControlState)
    where
        F: FnOnce(&mut ConversationControlState),
    {
        let mut map = self.conversations.lock().unwrap();
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(ConversationEntry::new);
        f(&mut entry.control);
        entry.control.updated_at_ms = now_ms();
        entry.touch();
        (entry.revision, entry.control.clone())
    }

    /// Read a consistent, client-agnostic `ConversationSnapshot` for `conversation_id`,
    /// hydrating `control` from durable storage without losing live execution state.
    pub fn snapshot_with_control(
        &self,
        conversation_id: &str,
        control: ConversationControlState,
    ) -> ConversationSnapshot {
        let mut snap = self.snapshot(conversation_id);
        snap.control = control;
        snap
    }

    /// Read a consistent, client-agnostic `ConversationSnapshot` for `conversation_id`.
    pub fn snapshot(&self, conversation_id: &str) -> ConversationSnapshot {
        let pending = self.interactions.pending_for_conversation(conversation_id);
        let map = self.conversations.lock().unwrap();
        if let Some(entry) = map.get(conversation_id) {
            let phase = if entry.phase == ConversationPhase::Running && !pending.is_empty() {
                ConversationPhase::WaitingInteraction
            } else {
                entry.phase
            };
            ConversationSnapshot {
                schema_version: RUNTIME_SNAPSHOT_SCHEMA_VERSION,
                conversation_id: conversation_id.to_string(),
                revision: entry.revision,
                phase,
                active_run_id: entry.active_run_id.clone(),
                live_turn: entry.live_turn.clone(),
                pending_interactions: pending,
                control: entry.control.clone(),
                background_tasks: Vec::new(),
                last_error: entry.last_error.clone(),
                last_error_detail: entry.last_error_detail.clone(),
                updated_at_ms: entry.updated_at_ms,
            }
        } else {
            ConversationSnapshot {
                schema_version: RUNTIME_SNAPSHOT_SCHEMA_VERSION,
                conversation_id: conversation_id.to_string(),
                revision: 0,
                phase: if pending.is_empty() {
                    ConversationPhase::Idle
                } else {
                    ConversationPhase::WaitingInteraction
                },
                active_run_id: None,
                live_turn: None,
                pending_interactions: pending,
                control: ConversationControlState::default(),
                background_tasks: Vec::new(),
                last_error: None,
                last_error_detail: None,
                updated_at_ms: now_ms(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interaction_hub_preserves_fifo_order_isolates_conversations_and_unblocks_on_delete() {
        let hub = InteractionHub::new();
        let exp = now_ms() + 60_000;

        // Register two concurrent approvals in conv-A (with UUIDs out of alphabetical order!)
        let rx_a1 = hub.register_approval(
            "zzz_first".into(),
            "conv-A".into(),
            "bash".into(),
            "cargo test".into(),
            "run tests".into(),
            json!({"command": "cargo test"}),
            exp,
        );
        let rx_a2 = hub.register_approval(
            "aaa_second".into(),
            "conv-A".into(),
            "write_file".into(),
            "src/lib.rs".into(),
            "edit sensitive file".into(),
            json!({"path": "src/lib.rs"}),
            exp,
        );
        // And a concurrent device tool in conv-B
        let rx_b1 = hub.register_device_tool(
            "dev_1".into(),
            "conv-B".into(),
            "device_get_location".into(),
            "location".into(),
            json!({}),
            Some("ios-1".into()),
            Some(exp),
        );

        // FIFO order in conv-A MUST put zzz_first BEFORE aaa_second (not alphabetical!)
        let pending_a = hub.pending_for_conversation("conv-A");
        assert_eq!(pending_a.len(), 2);
        assert_eq!(pending_a[0].request_id(), "zzz_first");
        assert_eq!(pending_a[1].request_id(), "aaa_second");

        // Cross-conversation resolution MUST be rejected!
        assert!(!hub.resolve_approval("conv-B", "zzz_first", ApprovalResolution::AllowOnce));
        assert!(!hub.resolve_device_tool(Some("conv-A"), "dev_1", json!({"ok": true})));

        // Resolve zzz_first with AllowSession -> grants session scope & unblocks rx_a1
        assert!(hub.resolve_approval("conv-A", "zzz_first", ApprovalResolution::AllowSession));
        assert_eq!(rx_a1.try_recv().unwrap(), true);
        assert!(hub.has_session_grant("conv-A", "bash", "cargo test"));
        assert!(!hub.has_session_grant("conv-B", "bash", "cargo test"));

        assert!(!hub.resolve_approval("conv-A", "aaa_second", ApprovalResolution::AllowSession));
        assert!(!hub.has_session_grant("conv-A", "write_file", "src/lib.rs"));

        // Deleting conv-A immediately unblocks remaining rx_a2 with Deny and clears grants!
        assert_eq!(hub.cancel_conversation("conv-A", true), 1);
        assert_eq!(rx_a2.try_recv().unwrap(), false);
        assert!(!hub.has_session_grant("conv-A", "bash", "cargo test"));
        assert!(!hub.conversation_needs_response("conv-A"));

        // conv-B is completely unaffected and resolves cleanly by strict (conv-B, dev_1)
        assert!(hub.conversation_needs_response("conv-B"));
        assert!(hub.resolve_device_tool(Some("conv-B"), "dev_1", json!({"ok": true, "lat": 1.0})));
        assert_eq!(rx_b1.try_recv().unwrap()["lat"], json!(1.0));
        assert!(!hub.any_needs_response());
    }

    #[test]
    fn conversation_runtime_handles_stream_reset_tool_lifecycle_error_preservation_and_cancel() {
        let rt = ConversationRuntime::new();
        let cancel = Arc::new(AtomicBool::new(false));
        let rev0 = rt.begin_turn("conv-1", "run-1".into(), "gpt-5".into(), Arc::clone(&cancel));
        assert!(rev0 > 0);

        rt.apply_event(
            "conv-1",
            &AgentEvent::ReasoningDelta {
                delta: "bad attempt thinking".into(),
            },
        );
        rt.apply_event(
            "conv-1",
            &AgentEvent::TextDelta {
                delta: "bad attempt text".into(),
            },
        );
        // StreamReset MUST clear partial text & reasoning cleanly!
        rt.apply_event("conv-1", &AgentEvent::StreamReset);
        rt.apply_event(
            "conv-1",
            &AgentEvent::ReasoningDelta {
                delta: "clean reasoning".into(),
            },
        );
        rt.apply_event(
            "conv-1",
            &AgentEvent::TextDelta {
                delta: "partial good answer".into(),
            },
        );
        rt.apply_event(
            "conv-1",
            &AgentEvent::ToolStarted {
                call_id: "tc-1".into(),
                name: "bash".into(),
                arguments: json!({"command": "cargo test"}),
            },
        );

        // Registering an approval for this foreground turn automatically reflects WaitingInteraction!
        let rx = rt.interactions().register_approval_for_run(
            "req-1".into(),
            "conv-1".into(),
            Some("run-1".into()),
            "bash".into(),
            "cargo test".into(),
            "cautious".into(),
            json!({"command": "cargo test"}),
            now_ms() + 60_000,
        );
        let snap = rt.snapshot("conv-1");
        assert_eq!(snap.phase, ConversationPhase::WaitingInteraction);
        assert_eq!(snap.pending_interactions.len(), 1);
        assert_eq!(snap.live_turn.as_ref().unwrap().text, "partial good answer");
        assert_eq!(
            snap.live_turn.as_ref().unwrap().tool_calls[0].status,
            ToolCallStatus::Running
        );

        let live_tool = snap.live_turn.as_ref().unwrap().tool_calls[0].to_legacy_web_json();
        assert_eq!(live_tool["arguments"]["command"], "cargo test");
        assert_eq!(live_tool["status"], "running");
        assert!(live_tool.get("ok").is_none());

        // Failing the turn mid-stream MUST:
        // 1) unblock pending approval with Deny
        // 2) preserve partial streamed text & reasoning
        // 3) mark still-running tool call as Failed (never stuck Running!)
        // 4) transition phase to Failed (never stuck Running!)
        let artifact = rt
            .finish_turn_error("conv-1", "upstream 502".into())
            .expect("artifact");
        assert_eq!(rx.try_recv().unwrap(), false);
        assert_eq!(artifact.text, "partial good answer");
        assert_eq!(artifact.reasoning, "clean reasoning");
        assert_eq!(artifact.tool_calls[0].status, ToolCallStatus::Failed);
        assert!(artifact.tool_calls[0].is_error);
        let stored_tool = artifact.tool_calls[0].to_legacy_web_json();
        assert_eq!(stored_tool["arguments"], live_tool["arguments"]);
        assert_eq!(stored_tool["status"], "failed");
        assert_eq!(stored_tool["ok"], false);
        let meta = artifact.to_canonical_meta();
        assert_eq!(meta["reasoning"], json!("clean reasoning"));
        assert_eq!(meta["tool_calls"][0]["status"], json!("failed"));

        let after_err = rt.snapshot("conv-1");
        assert_eq!(after_err.phase, ConversationPhase::Failed);
        assert!(after_err.live_turn.is_none());
        assert!(after_err.pending_interactions.is_empty());
        assert_eq!(after_err.last_error.as_deref(), Some("upstream 502"));
        assert!(after_err.revision > snap.revision);

        // Next turn cancellation unblocks immediately and sets cancel flag
        let cancel2 = Arc::new(AtomicBool::new(false));
        rt.begin_turn("conv-1", "run-2".into(), "gpt-5".into(), Arc::clone(&cancel2));
        assert!(rt.request_cancel("conv-1"));
        assert!(cancel2.load(Ordering::SeqCst));
        assert_eq!(rt.snapshot("conv-1").phase, ConversationPhase::Cancelling);
        let cancelled_art = rt
            .finish_turn_ok("conv-1", "", TokenUsage::default(), true)
            .unwrap();
        assert!(cancelled_art.cancelled);
        assert_eq!(rt.snapshot("conv-1").phase, ConversationPhase::Idle);
    }

    #[test]
    fn rc10_stream_reset_preserves_pre_tool_committed_text_and_clears_current_step() {
        let rt = ConversationRuntime::new();
        let cancel = Arc::new(AtomicBool::new(false));
        rt.begin_turn("conv-sr", "run-1".into(), "gpt-5".into(), cancel);
        rt.apply_event(
            "conv-sr",
            &AgentEvent::TextDelta {
                delta: "Step 1 intro.".into(),
            },
        );
        rt.apply_event(
            "conv-sr",
            &AgentEvent::ReasoningDelta {
                delta: "Step 1 thought.".into(),
            },
        );
        rt.apply_event(
            "conv-sr",
            &AgentEvent::ToolStarted {
                call_id: "c1".into(),
                name: "read_file".into(),
                arguments: json!({"path": "a.rs"}),
            },
        );
        rt.apply_event(
            "conv-sr",
            &AgentEvent::ToolFinished {
                call_id: "c1".into(),
                name: "read_file".into(),
                is_error: false,
                summary: "ok".into(),
                effects: Vec::new(),
                full_output_ref: None,
            },
        );
        rt.apply_event(
            "conv-sr",
            &AgentEvent::TextDelta {
                delta: "Uncommitted draft".into(),
            },
        );
        rt.apply_event(
            "conv-sr",
            &AgentEvent::ReasoningDelta {
                delta: "Uncommitted thought".into(),
            },
        );
        rt.apply_event("conv-sr", &AgentEvent::ToolStarted {
            call_id: "c1".into(),
            name: "read_file".into(),
            arguments: json!({"path": "a.rs"}),
        });
        rt.apply_event("conv-sr", &AgentEvent::ToolFinished {
            call_id: "c1".into(),
            name: "read_file".into(),
            is_error: false,
            summary: "ok".into(),
            effects: Vec::new(),
            full_output_ref: None,
        });
        rt.apply_event("conv-sr", &AgentEvent::StreamReset);

        let snap = rt.snapshot("conv-sr");
        let live = snap.live_turn.as_ref().unwrap();
        assert_eq!(live.tool_calls.len(), 1);
        assert_eq!(live.tool_calls[0].status, ToolCallStatus::Completed);
        assert_eq!(live.text, "Step 1 intro.");
        assert_eq!(live.reasoning, "Step 1 thought.");
    }

    #[test]
    fn request_cancel_unblocks_pending_interactions_without_active_conversation_entry() {
        let rt = ConversationRuntime::new();
        let rx = rt.interactions().register_question(
            "req-1".into(),
            "conv-orphan".into(),
            "Continue?".into(),
            vec!["yes".into()],
            None,
        );
        assert!(rt.request_cancel("conv-orphan"));
        assert_eq!(rx.recv().unwrap(), None);
        assert!(!rt.request_cancel("conv-orphan"));
    }

    #[test]
    fn conversation_snapshot_serializes_and_defaults_background_tasks() {
        let rt = ConversationRuntime::new();
        let mut snap = rt.snapshot("conv-bg");
        assert!(snap.background_tasks.is_empty());

        snap.background_tasks.push(BackgroundTaskSummary {
            id: "task_123456789abc".into(),
            title: "Audit core".into(),
            role: "Code Researcher".into(),
            status: "running".into(),
            kind: "subagent".into(),
            summary: Some("Running grep".into()),
            active_tool: Some("grep".into()),
            steps: 3,
            parent_task_id: None,
            child_session_id: Some("sub_task_123456789abc".into()),
            worktree_path: Some("/tmp/wt".into()),
            branch: Some("nola-task-123".into()),
            updated_at_ms: 1_700_000_000_000,
        });

        let json_val = serde_json::to_value(&snap).unwrap();
        assert_eq!(json_val["schema_version"], json!(1));
        assert_eq!(json_val["background_tasks"].as_array().unwrap().len(), 1);
        assert_eq!(json_val["background_tasks"][0]["id"], json!("task_123456789abc"));
        assert_eq!(json_val["background_tasks"][0]["active_tool"], json!("grep"));
        assert_eq!(json_val["background_tasks"][0]["steps"], json!(3));

        let roundtrip: ConversationSnapshot = serde_json::from_value(json_val.clone()).unwrap();
        assert_eq!(roundtrip.background_tasks, snap.background_tasks);

        // Older snapshots lacking `background_tasks` deserialize cleanly with an empty vec.
        let mut legacy = json_val;
        legacy.as_object_mut().unwrap().remove("background_tasks");
        let parsed_legacy: ConversationSnapshot = serde_json::from_value(legacy).unwrap();
        assert!(parsed_legacy.background_tasks.is_empty());
    }

    #[test]
    fn finish_turn_ok_preserves_background_subagent_approvals_while_request_cancel_cancels_all() {
        let rt = ConversationRuntime::new();
        let cancel = Arc::new(AtomicBool::new(false));
        rt.begin_turn("conv-bg-ap", "run_1".into(), "gpt-5".into(), cancel);

        let exp = now_ms() + 60_000;
        // Parent turn's own approval (bound to run_1)
        let rx_parent = rt.interactions().register_approval_for_run(
            "req_parent".into(),
            "conv-bg-ap".into(),
            Some("run_1".into()),
            "bash".into(),
            "ls".into(),
            "parent".into(),
            json!({"command": "ls"}),
            exp,
        );
        // Background subagent approval with run_id: None
        let rx_sub_none = rt.interactions().register_approval(
            "req_sub_none".into(),
            "conv-bg-ap".into(),
            "bash".into(),
            "cargo test".into(),
            "subagent".into(),
            json!({"command": "cargo test"}),
            exp,
        );
        // Background subagent approval with distinct child run_id
        let rx_sub_id = rt.interactions().register_approval_for_run(
            "req_sub_id".into(),
            "conv-bg-ap".into(),
            Some("sub_run".into()),
            "write_file".into(),
            "a.rs".into(),
            "subagent".into(),
            json!({"path": "a.rs"}),
            exp,
        );

        let art = rt
            .finish_turn_ok("conv-bg-ap", "parent done", TokenUsage::default(), false)
            .expect("artifact");
        assert_eq!(art.run_id, "run_1");

        // Parent's own run_1 interaction MUST be cancelled.
        assert_eq!(rx_parent.try_recv().unwrap(), false);

        // Background subagent approvals MUST still be pending (NOT auto-denied)!
        assert!(matches!(
            rx_sub_none.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        assert!(matches!(
            rx_sub_id.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        let remaining = rt.interactions().pending_for_conversation("conv-bg-ap");
        assert_eq!(remaining.len(), 2);
        assert_eq!(remaining[0].request_id(), "req_sub_none");
        assert_eq!(remaining[1].request_id(), "req_sub_id");

        // Explicit request_cancel MUST still cancel ALL remaining interactions.
        assert!(rt.request_cancel("conv-bg-ap"));
        assert_eq!(rx_sub_none.try_recv().unwrap(), false);
        assert_eq!(rx_sub_id.try_recv().unwrap(), false);
        assert!(rt.interactions().pending_for_conversation("conv-bg-ap").is_empty());
    }

    #[test]
    fn conversation_snapshot_serializes_last_error_detail_additively_and_clears_on_next_turn() {
        use nola_types::{ErrorCategory, RecoveryAction};

        let rt = ConversationRuntime::new();
        let cancel = Arc::new(AtomicBool::new(false));
        rt.begin_turn("conv-err", "run-1".into(), "gpt-5".into(), cancel);

        let canonical = CanonicalError::from_code("rate_limited", "Rate limit exceeded.")
            .with_retry_after_ms(5_000)
            .with_debug_detail("provider 429 raw stack");

        let artifact = rt
            .finish_turn_error_canonical("conv-err", canonical.clone())
            .expect("artifact");
        assert_eq!(artifact.error.as_deref(), Some("Rate limit exceeded."));

        let snap = rt.snapshot("conv-err");
        assert_eq!(snap.phase, ConversationPhase::Failed);
        assert_eq!(snap.last_error.as_deref(), Some("Rate limit exceeded."));
        assert_eq!(snap.last_error_detail.as_ref(), Some(&canonical));

        let json_val = serde_json::to_value(&snap).unwrap();
        assert_eq!(json_val["schema_version"], json!(1));
        assert_eq!(json_val["last_error"], json!("Rate limit exceeded."));
        assert_eq!(json_val["last_error_detail"]["code"], json!("rate_limited"));
        assert_eq!(json_val["last_error_detail"]["category"], json!("rate_limit"));
        assert_eq!(
            json_val["last_error_detail"]["recovery_action"],
            json!("wait_and_retry")
        );

        let roundtrip: ConversationSnapshot = serde_json::from_value(json_val.clone()).unwrap();
        assert_eq!(roundtrip.last_error_detail.as_ref(), Some(&canonical));

        // Legacy snapshots without `last_error_detail` deserialize cleanly with `None`.
        let mut legacy = json_val;
        legacy.as_object_mut().unwrap().remove("last_error_detail");
        let parsed_legacy: ConversationSnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(parsed_legacy.last_error.as_deref(), Some("Rate limit exceeded."));
        assert!(parsed_legacy.last_error_detail.is_none());

        // Starting a new turn clears both `last_error` and `last_error_detail`.
        let cancel2 = Arc::new(AtomicBool::new(false));
        rt.begin_turn("conv-err", "run-2".into(), "gpt-5".into(), cancel2);
        let next_snap = rt.snapshot("conv-err");
        assert!(next_snap.last_error.is_none());
        assert!(next_snap.last_error_detail.is_none());

        // Also verify `AgentError` -> `CanonicalError` conversions.
        let llm_err = crate::loop_runner::AgentError::Llm(nola_llm::LlmError::Status {
            status: 401,
            body: r#"{"error":{"message":"Bad key","trace":"internal_stack_frame"}}"#.into(),
        });
        let c_llm = CanonicalError::from(&llm_err);
        assert_eq!(c_llm.category, ErrorCategory::Auth);
        assert_eq!(c_llm.recovery_action, RecoveryAction::Reauthenticate);
        assert!(!c_llm.user_message.contains("internal_stack_frame"));
        assert!(c_llm
            .debug_detail
            .as_deref()
            .unwrap()
            .contains("internal_stack_frame"));

        let store_err = crate::loop_runner::AgentError::Store(
            nola_store::StoreError::IncompatibleSchema("legacy v1 db".into()),
        );
        let c_store = CanonicalError::from(&store_err);
        assert_eq!(c_store.category, ErrorCategory::Validation);
        assert_eq!(c_store.default_http_status(), 400);
        assert!(!c_store.user_message.contains("legacy v1 db"));
        assert!(c_store.debug_detail.as_deref().unwrap().contains("legacy v1 db"));

        let conflict_err = crate::loop_runner::AgentError::ConcurrentSessionConflict {
            session_id: "sess_1".into(),
            reason: "seq mismatch".into(),
        };
        let c_conflict = CanonicalError::from(&conflict_err);
        assert_eq!(c_conflict.category, ErrorCategory::Conflict);
        assert_eq!(c_conflict.recovery_action, RecoveryAction::RefreshState);

        let cancel_err = crate::loop_runner::AgentError::Cancelled;
        let c_cancel = CanonicalError::from(&cancel_err);
        assert_eq!(c_cancel.category, ErrorCategory::Cancelled);
        assert_eq!(c_cancel.recovery_action, RecoveryAction::None);
    }

    #[test]
    fn request_cancel_sets_cancel_flag_before_unblocking_waiting_interactions() {
        for iter in 0..32 {
            let rt = Arc::new(ConversationRuntime::new());
            let conv_id = format!("conv-cancel-order-{iter}");
            let cancel = Arc::new(AtomicBool::new(false));
            rt.begin_turn(&conv_id, format!("run-{iter}"), "gpt-5".into(), Arc::clone(&cancel));
            let rx = rt.interactions.register_approval(
                format!("req-{iter}"),
                conv_id.clone(),
                "bash".into(),
                "cargo test".into(),
                "needs approval".into(),
                json!({"command": "cargo test"}),
                now_ms() + 30_000,
            );
            let cancel_worker = Arc::clone(&cancel);
            let handle = std::thread::spawn(move || {
                let decision = rx.recv().expect("approval unblocked");
                assert!(!decision, "cancel must deny pending approval");
                cancel_worker.load(Ordering::SeqCst)
            });
            assert!(rt.request_cancel(&conv_id));
            let observed_cancel = handle.join().expect("worker joined");
            assert!(
                observed_cancel,
                "woken worker MUST observe cancel_flag == true immediately after unblock (iter {iter})"
            );
        }
    }

    #[test]
    fn interaction_hub_allow_session_auto_approves_matching_peers_and_approve_all_pending_works() {
        let hub = InteractionHub::new();
        let conv = "conv-parallel-approvals";
        let exp = now_ms() + 60_000;

        // Register 2 identical non-sensitive approvals, 1 different approval, 1 sensitive approval, and 1 question.
        let rx1 = hub.register_approval(
            "req-1".into(),
            conv.into(),
            "bash".into(),
            "cwd:/ws|command:cargo test".into(),
            "cautious".into(),
            json!({"command": "cargo test"}),
            exp,
        );
        let rx2 = hub.register_approval(
            "req-2".into(),
            conv.into(),
            "bash".into(),
            "cwd:/ws|command:cargo test".into(),
            "cautious".into(),
            json!({"command": "cargo test"}),
            exp,
        );
        let rx_other = hub.register_approval(
            "req-other".into(),
            conv.into(),
            "bash".into(),
            "cwd:/ws|command:cargo clippy".into(),
            "cautious".into(),
            json!({"command": "cargo clippy"}),
            exp,
        );
        let rx_sensitive = hub.register_approval(
            "req-sens".into(),
            conv.into(),
            "read_file".into(),
            "path:/ws/.env".into(),
            "sensitive file read requires confirmation: .env".into(),
            json!({"path": ".env"}),
            exp,
        );
        let rx_q = hub.register_question(
            "q-1".into(),
            conv.into(),
            "Continue?".into(),
            vec!["Yes".into()],
            Some(exp),
        );

        // Resolving req-1 with AllowSession must auto-approve matching req-2 too!
        assert!(hub.resolve_approval(conv, "req-1", ApprovalResolution::AllowSession));
        assert_eq!(rx1.try_recv().unwrap(), true);
        assert_eq!(rx2.try_recv().unwrap(), true);
        // Non-matching approval and question remain pending.
        assert!(rx_other.try_recv().is_err());
        assert!(rx_sensitive.try_recv().is_err());
        assert!(rx_q.try_recv().is_err());

        // Switching to allow_all calls approve_all_pending -> unblocks remaining approvals, keeps question!
        let approved_count = hub.approve_all_pending(conv);
        assert_eq!(approved_count, 2);
        assert_eq!(rx_other.try_recv().unwrap(), true);
        assert_eq!(rx_sensitive.try_recv().unwrap(), true);
        assert!(rx_q.try_recv().is_err());
        let remaining = hub.pending_for_conversation(conv);
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].request_id(), "q-1");
    }
}
