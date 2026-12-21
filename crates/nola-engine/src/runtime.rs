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

    fn enqueue(&self, conversation_id: String, now: i64, rec: PendingInteractionRecord) {
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        st.queues.entry(conversation_id).or_default().push_back(rec);
    }

    fn drain_conv_matching(
        st: &mut InteractionHubState,
        conversation_id: &str,
        mut pred: impl FnMut(&PendingInteractionRecord) -> bool,
    ) -> VecDeque<PendingInteractionRecord> {
        let mut drained = VecDeque::new();
        if let Some(queue) = st.queues.get_mut(conversation_id) {
            let mut kept = VecDeque::with_capacity(queue.len());
            while let Some(rec) = queue.pop_front() {
                if pred(&rec) {
                    drained.push_back(rec);
                } else {
                    kept.push_back(rec);
                }
            }
            *queue = kept;
            if queue.is_empty() {
                st.queues.remove(conversation_id);
            }
        }
        drained
    }

    fn take_matching_responder(
        &self,
        conversation_id: Option<&str>,
        request_id: &str,
        matches_kind: impl Fn(&InteractionResponder) -> bool,
    ) -> Option<InteractionResponder> {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        let is_match = |r: &PendingInteractionRecord| {
            r.view.request_id() == request_id && matches_kind(&r.responder)
        };
        let cid = match conversation_id {
            Some(cid) => cid.to_string(),
            None => st
                .queues
                .iter()
                .find(|(_, q)| q.front().is_some_and(is_match))
                .map(|(cid, _)| cid.clone())?,
        };
        let queue = st.queues.get_mut(&cid)?;
        if !is_match(queue.front()?) {
            return None;
        }
        let rec = queue.pop_front()?;
        if queue.is_empty() {
            st.queues.remove(&cid);
        }
        Some(rec.responder)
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
        self.register_approval_for_run_with_profile(
            request_id,
            conversation_id,
            run_id,
            tool_name,
            target_key,
            reason,
            arguments,
            expires_at_ms,
            nola_types::PermissionProfile::WorkspaceAuto,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_approval_for_run_with_profile(
        &self,
        request_id: String,
        conversation_id: String,
        run_id: Option<String>,
        tool_name: String,
        target_key: String,
        reason: String,
        arguments: Value,
        expires_at_ms: i64,
        profile: nola_types::PermissionProfile,
    ) -> mpsc::Receiver<bool> {
        let (tx, rx) = mpsc::channel();
        let now = now_ms();
        let meta = crate::policy::classify_approval_metadata_for_profile(
            &tool_name, &arguments, &reason, profile,
        );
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
        self.enqueue(conversation_id, now, rec);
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
        self.enqueue(conversation_id, now, rec);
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
        self.enqueue(conversation_id, now, rec);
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
        self.peek_approval_with_reason(conversation_id, request_id)
            .map(|(tool_name, arguments, _reason, allow_session_grant)| {
                (tool_name, arguments, allow_session_grant)
            })
    }

    /// Inspect a pending approval including its approval reason.
    /// Returns `(tool_name, arguments, reason, allow_session_grant)`.
    pub fn peek_approval_with_reason(
        &self,
        conversation_id: &str,
        request_id: &str,
    ) -> Option<(String, Value, String, bool)> {
        let now = now_ms();
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now);
        st.queues.get(conversation_id)?.iter().find_map(|rec| match &rec.view {
            PendingInteractionView::Approval {
                request_id: rid,
                tool_name,
                arguments,
                reason,
                allow_session_grant,
                ..
            } if rid == request_id => Some((
                tool_name.clone(),
                arguments.clone(),
                reason.clone(),
                *allow_session_grant,
            )),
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
            let Some(head) = queue.front().filter(|r| {
                r.view.request_id() == request_id
                    && matches!(r.responder, InteractionResponder::Approval { .. })
            }) else {
                return false;
            };
            if matches!(
                resolution,
                ApprovalResolution::AllowSession | ApprovalResolution::AllowAlways
            ) && matches!(
                head.view,
                PendingInteractionView::Approval {
                    allow_session_grant: false,
                    ..
                }
            ) {
                return false;
            }
            let rec = queue.pop_front().expect("validated queue head");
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
            // Drain & auto-approve any other queued parallel approvals matching `(tool_name, target_key)`.
            let peers = Self::drain_conv_matching(&mut st, conversation_id, |rec| {
                matches!(
                    &rec.view,
                    PendingInteractionView::Approval {
                        allow_session_grant: true,
                        tool_name: ref tn,
                        target_key: ref tk,
                        ..
                    } if tn == &tool_name && tk == &target_key
                )
            });
            drop(st);
            for rec in peers {
                if let InteractionResponder::Approval { tx: peer_tx, .. } = rec.responder {
                    let _ = peer_tx.send(true);
                }
            }
        }
        true
    }

    /// Approve and unblock ALL currently queued pending approval requests for `conversation_id`
    /// (e.g. when the user switches the conversation permission profile to `allow_all` mid-turn).
    /// Non-approval interactions (user questions, device tools) are left untouched.
    pub fn approve_all_pending(&self, conversation_id: &str) -> usize {
        let now = now_ms();
        let drained = {
            let mut st = self.state.lock().unwrap();
            Self::prune_expired_locked(&mut st, now);
            Self::drain_conv_matching(&mut st, conversation_id, |rec| {
                matches!(rec.responder, InteractionResponder::Approval { .. })
            })
        };
        let count = drained.len();
        for rec in drained {
            if let InteractionResponder::Approval { tx, .. } = rec.responder {
                let _ = tx.send(true);
            }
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
        match self.take_matching_responder(conversation_id, request_id, |r| {
            matches!(r, InteractionResponder::UserQuestion { .. })
        }) {
            Some(InteractionResponder::UserQuestion { tx }) => tx.send(answer).is_ok(),
            _ => false,
        }
    }

    /// Resolve a device-tool request strictly matching `request_id` (and optional `conversation_id`).
    pub fn resolve_device_tool(
        &self,
        conversation_id: Option<&str>,
        request_id: &str,
        payload: Value,
    ) -> bool {
        match self.take_matching_responder(conversation_id, request_id, |r| {
            matches!(r, InteractionResponder::DeviceTool { .. })
        }) {
            Some(InteractionResponder::DeviceTool { tx }) => tx.send(payload).is_ok(),
            _ => false,
        }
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
                Some(target) => {
                    Self::drain_conv_matching(&mut st, conversation_id, |r| r.view.run_id() == Some(target))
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

    /// Snapshot the waiting conversations once per directory, without cloning tool payloads.
    pub fn waiting_conversation_ids(&self) -> HashSet<String> {
        let mut st = self.state.lock().unwrap();
        Self::prune_expired_locked(&mut st, now_ms());
        st.queues.iter().filter(|(_, q)| !q.is_empty()).map(|(id, _)| id.clone()).collect()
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnActivityStage {
    #[default]
    Starting,
    Thinking,
    Exploring,
    Editing,
    Building,
    Testing,
    InspectingDevice,
    ControllingDesktop,
    RunningCommand,
    SearchingWeb,
    ConsultingMemory,
    Delegating,
    WaitingForUser,
    Responding,
}

impl TurnActivityStage {
    /// Derive the authoritative activity stage strictly from Core's tool presentation
    /// category (`tool_presentation_meta(name).display_category`) — never from prompt keywords.
    pub fn from_tool_name(tool_name: &str) -> Self {
        let lower = tool_name.trim().to_ascii_lowercase();
        if lower == "computer" || lower.starts_with("computer_") {
            return Self::ControllingDesktop;
        }
        match nola_types::tool_presentation_meta(tool_name).display_category {
            "read_file" | "workspace" | "changes" | "search_tools" | "read_output" => {
                Self::Exploring
            }
            "edit_file" => Self::Editing,
            "shell" => Self::RunningCommand,
            "web_search" | "web_read" => Self::SearchingWeb,
            "memory" | "skill" | "sop" => Self::ConsultingMemory,
            "subtask" => Self::Delegating,
            "ask_user" => Self::WaitingForUser,
            "ui_surface" | "goal_complete" => Self::Responding,
            _ => Self::Thinking,
        }
    }

    /// Refine the semantic phase using structured tool arguments (0-token local inspection
    /// of shell toolchain commands such as gradlew/xcodebuild/cargo/adb/pytest).
    pub fn from_tool_call(tool_name: &str, args: &Value) -> Self {
        let base = Self::from_tool_name(tool_name);
        if base != Self::RunningCommand {
            return base;
        }
        let Some(cmd) = args.get("command").and_then(|v| v.as_str()) else {
            return base;
        };
        let lower = cmd.to_ascii_lowercase();
        if lower.contains("adb ")
            || lower.contains("/adb")
            || lower.contains("uiautomator")
            || lower.contains("screencap")
            || lower.contains("simctl ")
        {
            return Self::InspectingDevice;
        }
        if lower.contains("cargo test")
            || lower.contains("xcodebuild test")
            || lower.contains("node --test")
            || lower.contains("pytest")
            || lower.contains("vitest")
            || lower.contains("jest")
            || lower.contains("gradlew ") && lower.contains("test")
            || lower.contains("npm test")
        {
            return Self::Testing;
        }
        if lower.contains("gradlew ")
            || lower.contains("xcodebuild ")
            || lower.contains("cargo build")
            || lower.contains("cargo check")
            || lower.contains("vite build")
            || lower.contains("npm run build")
            || lower.contains("npm --prefix") && lower.contains("run build")
        {
            return Self::Building;
        }
        base
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StageSummary {
    pub stage: TurnActivityStage,
    pub count: u32,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

impl ToolCallRecord {
    /// Canonical compact tool summary shape persisted in `chat_assistant` events.
    pub fn to_legacy_web_json(&self) -> Value {
        let mut record = json!({
            "callId": self.call_id,
            "name": self.name,
            "arguments": self.arguments,
            "status": self.status,
            "summary": self.summary,
            "started_at_ms": self.started_at_ms
        });
        if let Some(finished_at_ms) = self.finished_at_ms {
            record["finished_at_ms"] = json!(finished_at_ms);
        }
        if let Some(ref stage) = self.stage {
            record["stage"] = json!(stage);
        }
        if let Some(ref title) = self.title {
            record["title"] = json!(title);
        }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_attribution: Option<nola_types::ReplyAttribution>,
    pub text: String,
    pub reasoning: String,
    pub tool_calls: Vec<ToolCallRecord>,
    pub ui_surfaces: Vec<Value>,
    pub expert_replies: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_notice: Option<String>,
    pub usage: TokenUsage,
    #[serde(default)]
    pub stage: TurnActivityStage,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_detail: Option<String>,
    #[serde(default)]
    pub step_count: u32,
    #[serde(default)]
    pub stage_timeline: Vec<StageSummary>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

impl LiveTurnSnapshot {
    fn record_stage(&mut self, stage: TurnActivityStage, now: i64) {
        self.stage = stage;
        if let Some(last) = self.stage_timeline.last_mut() {
            if last.stage == stage {
                last.updated_at_ms = now;
                return;
            }
        }
        self.stage_timeline.push(StageSummary {
            stage,
            count: 1,
            started_at_ms: now,
            updated_at_ms: now,
        });
    }

    fn record_stage_action(&mut self, stage: TurnActivityStage, now: i64) {
        self.stage = stage;
        if let Some(last) = self.stage_timeline.last_mut() {
            if last.stage == stage {
                last.count = last.count.saturating_add(1);
                last.updated_at_ms = now;
                return;
            }
        }
        self.stage_timeline.push(StageSummary {
            stage,
            count: 1,
            started_at_ms: now,
            updated_at_ms: now,
        });
    }
}

/// Produce a concise, concrete human-readable action title for a tool invocation
/// strictly from its structured tool name and arguments (never raw user prompts).
pub fn format_tool_activity_title(name: &str, args: &Value) -> String {
    fn clip(s: &str, max_chars: usize) -> String {
        let trimmed = s.split_whitespace().collect::<Vec<_>>().join(" ");
        if trimmed.chars().count() <= max_chars {
            trimmed
        } else {
            let head: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
            format!("{head}…")
        }
    }
    fn basename(raw: &str) -> String {
        std::path::Path::new(raw)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| clip(raw, 40))
    }
    fn summarize_shell_command(raw: &str) -> String {
        let mut best_segment = raw.trim();
        for seg in raw.split(|c| c == ';' || c == '\n') {
            let s = seg.trim();
            if s.is_empty()
                || s.starts_with('#')
                || s.starts_with("set ")
                || s.starts_with("export ")
                || s.starts_with("cd ")
                || s.contains("(){")
                || s.starts_with("for ")
            {
                continue;
            }
            // Skip pure variable assignments like `d=$(cat ...)` or `adb=/path`
            if let Some((lhs, _)) = s.split_once('=') {
                if !lhs.is_empty()
                    && !lhs.contains(' ')
                    && lhs
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    continue;
                }
            }
            best_segment = s;
            break;
        }
        // Strip leading `cd ... && `
        let mut cleaned = best_segment.trim();
        while let Some((_, rest)) = cleaned.split_once("&&") {
            let left = cleaned.split("&&").next().unwrap_or("").trim();
            if left.starts_with("cd ") || left.starts_with("set ") || left.starts_with("export ") {
                cleaned = rest.trim();
            } else {
                break;
            }
        }
        // Highlight recognizable build/test/device toolchains cleanly
        let tokens: Vec<&str> = cleaned.split_whitespace().collect();
        if let Some(first) = tokens.first() {
            let bin = std::path::Path::new(first)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(first);
            match bin {
                "gradlew" => {
                    let task = tokens.iter().skip(1).find(|t| !t.starts_with('-')).copied();
                    return match task {
                        Some(t) => format!("Gradle {}", clip(t, 36)),
                        None => "Gradle build".to_string(),
                    };
                }
                "xcodebuild" => {
                    let action = tokens.iter().skip(1).find(|t| !t.starts_with('-')).copied();
                    return match action {
                        Some(a) => format!("Xcode {}", clip(a, 32)),
                        None => "Xcode build".to_string(),
                    };
                }
                "cargo" => {
                    let sub = tokens.get(1).copied().unwrap_or("build");
                    return format!("Cargo {}", clip(sub, 32));
                }
                "adb" => {
                    let rest = tokens
                        .iter()
                        .skip(1)
                        .skip_while(|t| **t == "-s" || t.starts_with("emulator-"))
                        .take(3)
                        .copied()
                        .collect::<Vec<_>>()
                        .join(" ");
                    if !rest.is_empty() {
                        return format!("ADB {}", clip(&rest, 36));
                    }
                    return "ADB command".to_string();
                }
                "git" => {
                    let sub = tokens.get(1).copied().unwrap_or("status");
                    return format!("Git {}", clip(sub, 32));
                }
                _ => {}
            }
        }
        format!("Run {}", clip(cleaned, 48))
    }

    // Prefer an explicit concise description if the caller provided one (e.g. bash/web/browser/subagent/custom)
    if let Some(desc) = args
        .get("description")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 80)
    {
        return clip(desc, 64);
    }

    match name {
        "read_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| {
                if let Some(pg) = args.get("page").and_then(|v| v.as_u64()) {
                    format!("Read {} (p.{pg})", basename(p))
                } else {
                    format!("Read {}", basename(p))
                }
            })
            .unwrap_or_else(|| "Read file".to_string()),
        "write_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| format!("Write {}", basename(p)))
            .unwrap_or_else(|| "Write file".to_string()),
        "edit_file" | "multi_edit_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| format!("Edit {}", basename(p)))
            .unwrap_or_else(|| "Edit file".to_string()),
        "delete_file" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| format!("Delete {}", basename(p)))
            .unwrap_or_else(|| "Delete file".to_string()),
        "bash" | "shell" | "run_command" => args
            .get("command")
            .and_then(|v| v.as_str())
            .map(summarize_shell_command)
            .unwrap_or_else(|| "Run command".to_string()),
        "bash_control" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
            match action {
                "wait_any" => "Wait background jobs".to_string(),
                "wait" => "Wait background job".to_string(),
                "send_input" => "Send input to job".to_string(),
                "kill" | "cancel" => "Stop background job".to_string(),
                _ => "Check background job".to_string(),
            }
        }
        "computer" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("action");
            match action {
                "open_item" => args
                    .get("target")
                    .and_then(|v| v.as_str())
                    .map(|t| format!("Open {}", basename(t)))
                    .unwrap_or_else(|| "Open item".to_string()),
                "activate_app" | "launch_app" => args
                    .get("app")
                    .or_else(|| args.get("target"))
                    .and_then(|v| v.as_str())
                    .map(|a| format!("Open {}", clip(a, 32)))
                    .unwrap_or_else(|| "Switch app".to_string()),
                "click_text" => args
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|t| format!("Click \"{}\"", clip(t, 28)))
                    .unwrap_or_else(|| "Click text".to_string()),
                "find_text" => args
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|t| format!("Find \"{}\"", clip(t, 28)))
                    .unwrap_or_else(|| "Find text".to_string()),
                "click" | "double_click" | "right_click" => {
                    match (args.get("x").and_then(|v| v.as_i64()), args.get("y").and_then(|v| v.as_i64())) {
                        (Some(x), Some(y)) => format!("Click ({x}, {y})"),
                        _ => "Click screen".to_string(),
                    }
                }
                "type_text" | "paste_text" => args
                    .get("text")
                    .and_then(|v| v.as_str())
                    .map(|t| format!("Type \"{}\"", clip(t, 24)))
                    .unwrap_or_else(|| "Type text".to_string()),
                "press_key" | "hotkey" => args
                    .get("key")
                    .or_else(|| args.get("keys"))
                    .and_then(|v| v.as_str())
                    .map(|k| format!("Press {}", clip(k, 24)))
                    .unwrap_or_else(|| "Press key".to_string()),
                "screenshot" => "Capture screen".to_string(),
                "scroll" => "Scroll screen".to_string(),
                _ => format!("Desktop {action}"),
            }
        }
        "git" => args
            .get("subcommand")
            .or_else(|| args.get("action"))
            .or_else(|| args.get("command"))
            .and_then(|v| v.as_str())
            .map(|s| format!("Git {}", clip(s, 36)))
            .unwrap_or_else(|| "Git operation".to_string()),
        "web_search" => args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|q| format!("Search \"{}\"", clip(q, 42)))
            .unwrap_or_else(|| "Search web".to_string()),
        "web_fetch" => args
            .get("url")
            .and_then(|v| v.as_str())
            .map(|u| {
                let target = u
                    .trim_start_matches("https://")
                    .trim_start_matches("http://");
                format!("Fetch {}", clip(target, 42))
            })
            .unwrap_or_else(|| "Fetch page".to_string()),
        "tool_search" => args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|q| format!("Find tools: {}", clip(q, 36)))
            .unwrap_or_else(|| "Find tools".to_string()),
        "grep" => args
            .get("pattern")
            .and_then(|v| v.as_str())
            .map(|p| format!("Grep \"{}\"", clip(p, 40)))
            .unwrap_or_else(|| "Search code".to_string()),
        "glob" => args
            .get("pattern")
            .and_then(|v| v.as_str())
            .map(|p| format!("Glob {}", clip(p, 40)))
            .unwrap_or_else(|| "Find files".to_string()),
        "list_dir" => args
            .get("path")
            .and_then(|v| v.as_str())
            .map(|p| format!("List {}", basename(p)))
            .unwrap_or_else(|| "List workspace".to_string()),
        "spawn_agent" | "delegate_expert" => {
            let role = args
                .get("expert_name")
                .or_else(|| args.get("expert"))
                .or_else(|| args.get("role"))
                .and_then(|v| v.as_str())
                .unwrap_or("subagent");
            let prompt = args
                .get("prompt")
                .or_else(|| args.get("task"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if prompt.is_empty() {
                format!("Delegate @{role}")
            } else {
                format!("Delegate @{role}: {}", clip(prompt, 40))
            }
        }
        "task_control" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("status");
            let tid = args.get("task_id").and_then(|v| v.as_str()).unwrap_or("");
            if tid.is_empty() {
                format!("Subagent {action}")
            } else {
                format!("Subagent {action} {}", clip(tid, 16))
            }
        }
        "set_workspace" => args
            .get("path")
            .or_else(|| args.get("workspace_root"))
            .and_then(|v| v.as_str())
            .map(|p| format!("Switch workspace to {}", basename(p)))
            .unwrap_or_else(|| "Switch workspace".to_string()),
        "list_experts" => "List saved experts".to_string(),
        _ if name.starts_with("memory_") => args
            .get("query")
            .and_then(|v| v.as_str())
            .map(|q| format!("Recall \"{}\"", clip(q, 36)))
            .unwrap_or_else(|| format!("Memory {}", name.trim_start_matches("memory_"))),
        _ if name.starts_with("browser_") || name.starts_with("chrome_native_") => {
            if let Some(u) = args.get("url").and_then(|v| v.as_str()) {
                let target = u.trim_start_matches("https://").trim_start_matches("http://");
                format!("Open {}", clip(target, 40))
            } else {
                let act = name
                    .trim_start_matches("chrome_native_")
                    .trim_start_matches("browser_")
                    .replace('_', " ");
                format!("Browser {act}")
            }
        }
        _ => name.to_string(),
    }
}

/// Extract a concise headline from streaming model reasoning (e.g., latest markdown
/// bold heading or first concise sentence) so thinking phases reflect real progress.
pub fn extract_reasoning_headline(reasoning: &str) -> Option<String> {
    let trimmed = reasoning.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut candidate: Option<&str> = None;
    for line in trimmed.lines().rev() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        if l.starts_with("**") && l.ends_with("**") && l.len() > 4 {
            candidate = Some(l.trim_matches('*').trim());
            break;
        }
        if l.starts_with('#') {
            let h = l.trim_start_matches('#').trim();
            if !h.is_empty() {
                candidate = Some(h);
                break;
            }
        }
    }
    let raw = candidate.unwrap_or_else(|| {
        trimmed
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim()
    });
    // Bound normalization while holding the runtime lock. A 47th character
    // distinguishes an exact 46-character title from one needing an ellipsis.
    let clean = raw.trim_start_matches(['-', '*', '•', '>', '#']).trim();
    let mut headline = String::new();
    let mut space = false;
    let mut count = 0;
    for ch in clean.split("**").flat_map(str::chars) {
        if ch.is_whitespace() {
            space = count > 0;
            continue;
        }
        if space {
            headline.push(' ');
            count += 1;
            space = false;
        }
        headline.push(ch);
        count += 1;
        if count > 46 {
            headline.truncate(headline.char_indices().nth(45).unwrap().0);
            headline.push('…');
            break;
        }
    }
    (count >= 3).then_some(headline)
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub active_toolset_ids: Vec<String>,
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
            active_toolset_ids: Vec::new(),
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub updated_at_ms: i64,
}

/// Complete, client-agnostic snapshot of a conversation's live execution state.
/// A user message queued on an active conversation turn, owned authoritatively by
/// `ConversationRuntime` across Web, macOS, iOS, Android, and CLI/TUI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedMessageItem {
    pub id: String,
    pub content: String,
    /// `"queue"` (FIFO after current turn) or `"steer"` (promote to front & interrupt active turn).
    pub mode: String,
    pub created_at_ms: i64,
}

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
    pub queued_messages: Vec<QueuedMessageItem>,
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
    turn_slot_owner: Option<Arc<AtomicBool>>,
    live_turn: Option<LiveTurnSnapshot>,
    committed_text_len: usize,
    committed_reasoning_len: usize,
    control: ConversationControlState,
    queued_messages: VecDeque<QueuedMessageItem>,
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
            turn_slot_owner: None,
            live_turn: None,
            committed_text_len: 0,
            committed_reasoning_len: 0,
            control: ConversationControlState::default(),
            queued_messages: VecDeque::new(),
            last_error: None,
            last_error_detail: None,
            updated_at_ms: now_ms(),
        }
    }

    fn is_active(&self) -> bool {
        self.turn_slot_owner.is_some()
            || self.cancel_flag.is_some()
            || self.active_run_id.is_some()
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

    /// Atomically reserve an exclusive turn slot for `conversation_id` and register its
    /// cooperative cancellation flag before `begin_turn` starts. Returns `false` if a turn
    /// is already reserved or active on this conversation (`409 conversation_busy`).
    pub fn try_reserve_turn(&self, conversation_id: &str, cancel_flag: Arc<AtomicBool>) -> bool {
        let mut map = self
            .conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(ConversationEntry::new);
        if entry.is_active() {
            return false;
        }
        entry.turn_slot_owner = Some(Arc::clone(&cancel_flag));
        entry.cancel_flag = Some(cancel_flag);
        true
    }

    /// Reserve the turn slot, waiting briefly (up to `max_wait`) if the previous turn is
    /// already cancelling (e.g., right after `steer_queued_message_now`), so immediate
    /// follow-up turns do not spuriously fail with `409 conversation_busy`.
    pub fn try_reserve_turn_wait_if_cancelling(
        &self,
        conversation_id: &str,
        cancel_flag: Arc<AtomicBool>,
        max_wait: std::time::Duration,
    ) -> bool {
        let deadline = std::time::Instant::now() + max_wait;
        loop {
            let is_cancelling = {
                let mut map = self
                    .conversations
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                let entry = map
                    .entry(conversation_id.to_string())
                    .or_insert_with(ConversationEntry::new);
                if !entry.is_active() {
                    entry.turn_slot_owner = Some(Arc::clone(&cancel_flag));
                    entry.cancel_flag = Some(cancel_flag);
                    return true;
                }
                entry.phase == ConversationPhase::Cancelling
                    || entry
                        .cancel_flag
                        .as_ref()
                        .is_some_and(|f| f.load(Ordering::Relaxed))
            };
            if !is_cancelling || std::time::Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }

    /// Release a previously reserved turn slot (typically from an RAII guard on exit/panic).
    /// Only releases if `cancel_flag` still matches the active slot owner. If the turn
    /// exited or panicked before calling `finish_turn_*`, finalizes any `Running` tool calls
    /// and unblocks pending interactions for that run so no orphaned lock or spinner remains.
    pub fn release_turn_slot(&self, conversation_id: &str, cancel_flag: &Arc<AtomicBool>) {
        let aborted_run_id = {
            let mut map = self
                .conversations
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let Some(entry) = map.get_mut(conversation_id) else {
                return;
            };
            let owns_slot = entry
                .turn_slot_owner
                .as_ref()
                .is_some_and(|existing| Arc::ptr_eq(existing, cancel_flag));
            let owns_cancel = entry
                .cancel_flag
                .as_ref()
                .is_some_and(|existing| Arc::ptr_eq(existing, cancel_flag));
            if !owns_slot && !owns_cancel {
                return;
            }
            if owns_slot {
                entry.turn_slot_owner = None;
            }
            if owns_cancel || (owns_slot && entry.cancel_flag.is_none()) {
                if owns_cancel {
                    entry.cancel_flag = None;
                }
                let run_id = entry.active_run_id.take();
                if let Some(mut turn) = entry.live_turn.take() {
                    let now = now_ms();
                    for tc in &mut turn.tool_calls {
                        if tc.status == ToolCallStatus::Running {
                            tc.status = ToolCallStatus::Failed;
                            tc.is_error = true;
                            if tc.summary.is_empty() {
                                tc.summary = "interrupted by turn abort".into();
                            }
                            tc.finished_at_ms = Some(now);
                        }
                    }
                    entry.phase = ConversationPhase::Failed;
                    entry.touch();
                    Some(turn.run_id)
                } else {
                    run_id
                }
            } else {
                None
            }
        };
        if let Some(run_id) = aborted_run_id {
            self.interactions
                .cancel_conversation_for_run(conversation_id, Some(&run_id), false);
        }
    }

    /// Returns `true` if `conversation_id` has a reserved or active turn.
    pub fn is_conversation_active(&self, conversation_id: &str) -> bool {
        self.conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(conversation_id)
            .is_some_and(ConversationEntry::is_active)
    }

    /// Returns the IDs of all conversations with a reserved or active turn.
    pub fn active_conversation_ids(&self) -> Vec<String> {
        self.conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(|(id, entry)| entry.is_active().then(|| id.clone()))
            .collect()
    }

    /// Returns the number of conversations with a reserved or active turn.
    pub fn active_run_count(&self) -> usize {
        self.conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|entry| entry.is_active())
            .count()
    }

    /// Returns the cooperative cancellation flag for `conversation_id`, if active.
    pub fn cancel_flag_for(&self, conversation_id: &str) -> Option<Arc<AtomicBool>> {
        let map = self
            .conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = map.get(conversation_id)?;
        entry
            .cancel_flag
            .clone()
            .or_else(|| entry.turn_slot_owner.clone())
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
        let mut map = self
            .conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if cancel_flag.load(Ordering::SeqCst) {
            match map.get(conversation_id) {
                None => return 0,
                Some(existing)
                    if existing
                        .turn_slot_owner
                        .as_ref()
                        .is_some_and(|f| !Arc::ptr_eq(f, &cancel_flag))
                        || existing
                            .cancel_flag
                            .as_ref()
                            .is_some_and(|f| !Arc::ptr_eq(f, &cancel_flag)) =>
                {
                    return existing.revision;
                }
                Some(_) => {}
            }
        }
        let entry = map
            .entry(conversation_id.to_string())
            .or_insert_with(ConversationEntry::new);
        entry.phase = if cancel_flag.load(Ordering::Acquire) {
            ConversationPhase::Cancelling
        } else {
            ConversationPhase::Running
        };
        entry.active_run_id = Some(run_id.clone());
        entry.cancel_flag = Some(cancel_flag);
        entry.last_error = None;
        entry.last_error_detail = None;
        entry.committed_text_len = 0;
        entry.committed_reasoning_len = 0;
        let resolved_model = (!model.trim().is_empty()).then(|| model.clone());
        entry.live_turn = Some(LiveTurnSnapshot {
            run_id,
            model,
            execution_backend: None,
            resolved_model,
            reasoning_effort: None,
            reply_attribution: None,
            text: String::new(),
            reasoning: String::new(),
            tool_calls: Vec::new(),
            ui_surfaces: Vec::new(),
            expert_replies: Vec::new(),
            compaction_notice: None,
            usage: TokenUsage::default(),
            stage: TurnActivityStage::Starting,
            stage_detail: None,
            step_count: 0,
            stage_timeline: vec![StageSummary {
                stage: TurnActivityStage::Starting,
                count: 1,
                started_at_ms: now,
                updated_at_ms: now,
            }],
            started_at_ms: now,
            updated_at_ms: now,
        });
        entry.touch();
        entry.revision
    }

    /// Attach or update authoritative execution routing and attribution metadata on the
    /// active `LiveTurnSnapshot` immediately after `begin_turn` or backend resolution.
    pub fn set_turn_routing(
        &self,
        conversation_id: &str,
        execution_backend: Option<String>,
        reasoning_effort: Option<String>,
        reply_attribution: Option<nola_types::ReplyAttribution>,
    ) {
        let mut map = self.conversations.lock().unwrap();
        let Some(entry) = map.get_mut(conversation_id) else {
            return;
        };
        if let Some(ref mut turn) = entry.live_turn {
            if let Some(backend) = execution_backend
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                turn.execution_backend = Some(backend);
            }
            if let Some(effort) = reasoning_effort
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                turn.reasoning_effort = Some(effort);
            }
            if let Some(attr) = reply_attribution {
                if let Some(ref model_id) = attr.model_id {
                    if !model_id.trim().is_empty() {
                        turn.resolved_model = Some(model_id.clone());
                    }
                }
                turn.reply_attribution = Some(attr);
            }
            turn.updated_at_ms = now_ms();
            entry.touch();
        }
    }

    /// Deterministically reduce an `AgentEvent` into the conversation's live state.
    pub fn apply_event(&self, conversation_id: &str, event: &AgentEvent) -> u64 {
        let now = now_ms();
        let mut map = self.conversations.lock().unwrap();
        let entry = if let Some(existing) = map.get_mut(conversation_id) {
            existing
        } else {
            map.entry(conversation_id.to_string())
                .or_insert_with(ConversationEntry::new)
        };
        match event {
            AgentEvent::SessionStarted { model, .. } => {
                if let Some(ref mut turn) = entry.live_turn {
                    if !model.is_empty() {
                        turn.model = model.clone();
                        turn.resolved_model = Some(model.clone());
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
                    if !turn.tool_calls.iter().any(|t| t.status == ToolCallStatus::Running) {
                        turn.record_stage(TurnActivityStage::Thinking, now);
                    }
                    turn.updated_at_ms = now;
                }
            }
            AgentEvent::TextDelta { delta } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.text.push_str(delta);
                    if !delta.is_empty() {
                        turn.record_stage(TurnActivityStage::Responding, now);
                    }
                    turn.updated_at_ms = now;
                }
            }
            AgentEvent::ReasoningDelta { delta } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.reasoning.push_str(delta);
                    if !delta.is_empty() {
                        turn.record_stage(TurnActivityStage::Thinking, now);
                        let should_scan = turn.stage_detail.is_none()
                            || delta.contains('\n')
                            || delta.contains("**")
                            || turn.reasoning.len() <= 512;
                        if should_scan {
                            let scan_slice = if turn.reasoning.len() > 1024 {
                                let mut start = turn.reasoning.len() - 1024;
                                while start < turn.reasoning.len() && !turn.reasoning.is_char_boundary(start) {
                                    start += 1;
                                }
                                if let Some(rel_nl) = turn.reasoning[start..].find('\n') {
                                    Some(&turn.reasoning[start + rel_nl + 1..])
                                } else if turn.stage_detail.is_none() {
                                    Some(&turn.reasoning[..])
                                } else {
                                    None
                                }
                            } else {
                                Some(turn.reasoning.as_str())
                            };
                            if let Some(slice) = scan_slice {
                                if let Some(headline) = extract_reasoning_headline(slice) {
                                    turn.stage_detail = Some(headline);
                                }
                            }
                        }
                    }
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
                            existing.stage = Some(
                                nola_types::classify_tool_execution_stage(name, arguments)
                                    .to_string(),
                            );
                            let refreshed_title = format_tool_activity_title(name, arguments);
                            existing.title =
                                (!refreshed_title.is_empty()).then_some(refreshed_title);
                            entry.touch();
                        }
                        return entry.revision;
                    } else {
                        let stage =
                            nola_types::classify_tool_execution_stage(name, arguments).to_string();
                        let title = format_tool_activity_title(name, arguments);
                        turn.tool_calls.push(ToolCallRecord {
                            call_id: call_id.clone(),
                            name: name.clone(),
                            arguments: arguments.clone(),
                            status: ToolCallStatus::Running,
                            is_error: false,
                            summary: String::new(),
                            started_at_ms: now,
                            finished_at_ms: None,
                            stage: Some(stage),
                            title: (!title.is_empty()).then_some(title.clone()),
                        });
                        turn.step_count = turn.step_count.saturating_add(1);
                        turn.record_stage_action(
                            TurnActivityStage::from_tool_call(name, arguments),
                            now,
                        );
                        turn.stage_detail = Some(title);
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
                        let stage = nola_types::classify_tool_execution_stage(name, &Value::Null)
                            .to_string();
                        let title = format_tool_activity_title(name, &Value::Null);
                        turn.tool_calls.push(ToolCallRecord {
                            call_id: call_id.clone(),
                            name: name.clone(),
                            arguments: Value::Null,
                            status,
                            is_error: *is_error,
                            summary: summary.clone(),
                            started_at_ms: now,
                            finished_at_ms: Some(now),
                            stage: Some(stage),
                            title: (!title.is_empty()).then_some(title),
                        });
                        turn.step_count = turn.step_count.saturating_add(1);
                    }
                    if let Some(running) = turn
                        .tool_calls
                        .iter()
                        .rev()
                        .find(|t| t.status == ToolCallStatus::Running)
                    {
                        let next_stage =
                            TurnActivityStage::from_tool_call(&running.name, &running.arguments);
                        turn.record_stage(next_stage, now);
                    } else {
                        turn.record_stage(TurnActivityStage::Thinking, now);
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
        let entry = if let Some(existing) = map.get_mut(conversation_id) {
            existing
        } else {
            map.entry(conversation_id.to_string())
                .or_insert_with(ConversationEntry::new)
        };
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
        let entry = if let Some(existing) = map.get_mut(conversation_id) {
            existing
        } else {
            map.entry(conversation_id.to_string())
                .or_insert_with(ConversationEntry::new)
        };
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
            let mut map = self
                .conversations
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = map.get_mut(conversation_id) {
                if matches!(
                    entry.phase,
                    ConversationPhase::Running | ConversationPhase::WaitingInteraction
                ) {
                    entry.phase = ConversationPhase::Cancelling;
                    entry.touch();
                }
                entry
                    .cancel_flag
                    .clone()
                    .or_else(|| entry.turn_slot_owner.clone())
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

    fn finish_turn_inner(
        &self,
        conversation_id: &str,
        final_text: Option<&str>,
        usage: Option<TokenUsage>,
        cancelled: bool,
        error: Option<CanonicalError>,
    ) -> Option<CompletedTurnArtifact> {
        let now = now_ms();
        let is_err = error.is_some();
        let error_message = error.as_ref().map(|e| e.user_message.clone());
        let artifact = {
            let mut map = self.conversations.lock().unwrap();
            let entry = map.get_mut(conversation_id)?;
            let mut turn = entry.live_turn.take()?;
            for tc in &mut turn.tool_calls {
                if tc.status == ToolCallStatus::Running {
                    let failed = is_err || cancelled;
                    tc.status = if failed { ToolCallStatus::Failed } else { ToolCallStatus::Completed };
                    tc.is_error = failed;
                    if is_err && tc.summary.is_empty() {
                        tc.summary = "interrupted by turn error".into();
                    }
                    tc.finished_at_ms = Some(now);
                }
            }
            let text = final_text
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or(turn.text);
            entry.phase = if is_err { ConversationPhase::Failed } else { ConversationPhase::Idle };
            entry.active_run_id = None;
            entry.cancel_flag = None;
            entry.last_error = error_message.clone();
            entry.last_error_detail = error;
            entry.touch();
            CompletedTurnArtifact {
                run_id: turn.run_id,
                text,
                reasoning: turn.reasoning,
                tool_calls: turn.tool_calls,
                ui_surfaces: turn.ui_surfaces,
                expert_replies: turn.expert_replies,
                usage: usage.unwrap_or(turn.usage),
                cancelled,
                error: error_message,
            }
        };
        self.interactions
            .cancel_conversation_for_run(conversation_id, Some(&artifact.run_id), false);
        Some(artifact)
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
        self.finish_turn_inner(conversation_id, Some(final_text), Some(usage), cancelled, None)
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
        self.finish_turn_inner(conversation_id, None, None, false, Some(error))
    }

    /// Delete all runtime state, cancel any active run, and drain/unblock all pending
    /// interactions + session grants for `conversation_id`.
    pub fn delete_conversation(&self, conversation_id: &str) {
        let (flag, slot_flag) = {
            let mut map = self
                .conversations
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            match map.remove(conversation_id) {
                Some(entry) => (entry.cancel_flag, entry.turn_slot_owner),
                None => (None, None),
            }
        };
        if let Some(f) = flag {
            f.store(true, Ordering::SeqCst);
        }
        if let Some(f) = slot_flag {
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
        let entry = if let Some(existing) = map.get_mut(conversation_id) {
            existing
        } else {
            map.entry(conversation_id.to_string())
                .or_insert_with(ConversationEntry::new)
        };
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
        let entry = if let Some(existing) = map.get_mut(conversation_id) {
            existing
        } else {
            map.entry(conversation_id.to_string())
                .or_insert_with(ConversationEntry::new)
        };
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
        self.snapshot_inner(conversation_id, Some(control))
    }

    /// Enqueue a user message while a conversation is active.
    /// - `mode == "steer"`: pushes to the front of the queue and cancels the active run so this
    ///   message executes immediately once the interrupted turn unwinds.
    /// - `mode == "queue"` (default): appends to the back in strict FIFO order.
    pub fn enqueue_message(
        &self,
        conversation_id: &str,
        content: String,
        mode: &str,
    ) -> Result<(QueuedMessageItem, Vec<QueuedMessageItem>, bool), &'static str> {
        const MAX_QUEUED_MESSAGES: usize = 20;
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err("empty_message");
        }
        let normalized_mode = if mode.eq_ignore_ascii_case("steer") { "steer" } else { "queue" };
        static NEXT_QUEUE_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let now = now_ms();
        let seq = NEXT_QUEUE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let item = QueuedMessageItem {
            id: format!("q-{now}-{seq}"),
            content: trimmed.to_string(),
            mode: normalized_mode.to_string(),
            created_at_ms: now,
        };
        let (list, should_cancel) = {
            let mut map = self.conversations.lock().unwrap_or_else(|e| e.into_inner());
            let entry = map
                .entry(conversation_id.to_string())
                .or_insert_with(ConversationEntry::new);
            if entry.queued_messages.len() >= MAX_QUEUED_MESSAGES {
                return Err("queue_full");
            }
            if normalized_mode == "steer" {
                entry.queued_messages.push_front(item.clone());
            } else {
                entry.queued_messages.push_back(item.clone());
            }
            entry.touch();
            let list: Vec<QueuedMessageItem> = entry.queued_messages.iter().cloned().collect();
            (list, normalized_mode == "steer" && entry.is_active())
        };
        let cancelled = if should_cancel {
            self.request_cancel(conversation_id)
        } else {
            false
        };
        Ok((item, list, cancelled))
    }

    /// Promote an existing queued message to the front and immediately cancel any active run.
    pub fn steer_queued_message_now(
        &self,
        conversation_id: &str,
        item_id: &str,
    ) -> Option<(QueuedMessageItem, Vec<QueuedMessageItem>, bool)> {
        let (promoted, list, should_cancel) = {
            let mut map = self.conversations.lock().unwrap_or_else(|e| e.into_inner());
            let entry = map.get_mut(conversation_id)?;
            let pos = entry.queued_messages.iter().position(|it| it.id == item_id)?;
            let mut item = entry.queued_messages.remove(pos)?;
            item.mode = "steer".to_string();
            entry.queued_messages.push_front(item.clone());
            entry.touch();
            let list: Vec<QueuedMessageItem> = entry.queued_messages.iter().cloned().collect();
            (item, list, entry.is_active())
        };
        let cancelled = if should_cancel {
            self.request_cancel(conversation_id)
        } else {
            false
        };
        Some((promoted, list, cancelled))
    }

    /// Remove a queued message by id.
    pub fn remove_queued_message(
        &self,
        conversation_id: &str,
        item_id: &str,
    ) -> (bool, Vec<QueuedMessageItem>) {
        let mut map = self.conversations.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = map.get_mut(conversation_id) else {
            return (false, Vec::new());
        };
        let before = entry.queued_messages.len();
        entry.queued_messages.retain(|it| it.id != item_id);
        let removed = entry.queued_messages.len() != before;
        if removed {
            entry.touch();
        }
        (removed, entry.queued_messages.iter().cloned().collect())
    }

    /// Pop the next queued message in FIFO (or steer-promoted front) order.
    pub fn pop_next_queued_message(
        &self,
        conversation_id: &str,
    ) -> (Option<QueuedMessageItem>, Vec<QueuedMessageItem>) {
        let mut map = self.conversations.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = map.get_mut(conversation_id) else {
            return (None, Vec::new());
        };
        let next = entry.queued_messages.pop_front();
        if next.is_some() {
            entry.touch();
        }
        (next, entry.queued_messages.iter().cloned().collect())
    }

    /// List queued messages for `conversation_id`.
    pub fn queued_messages(&self, conversation_id: &str) -> Vec<QueuedMessageItem> {
        self.conversations
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(conversation_id)
            .map(|e| e.queued_messages.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Read just the foreground identity without cloning the live transcript.
    pub fn active_run_id(&self, conversation_id: &str) -> Option<String> {
        self.conversations
            .lock()
            .unwrap()
            .get(conversation_id)?
            .active_run_id
            .clone()
    }

    /// Read a consistent, client-agnostic `ConversationSnapshot` for `conversation_id`.
    pub fn snapshot(&self, conversation_id: &str) -> ConversationSnapshot {
        self.snapshot_inner(conversation_id, None)
    }

    fn snapshot_inner(
        &self,
        conversation_id: &str,
        override_control: Option<ConversationControlState>,
    ) -> ConversationSnapshot {
        let pending = self.interactions.pending_for_conversation(conversation_id);
        let map = self.conversations.lock().unwrap();
        if let Some(entry) = map.get(conversation_id) {
            let phase = if entry.phase == ConversationPhase::Running && !pending.is_empty() {
                ConversationPhase::WaitingInteraction
            } else {
                entry.phase
            };
            let mut live_turn = entry.live_turn.clone();
            if phase == ConversationPhase::WaitingInteraction {
                if let Some(ref mut turn) = live_turn {
                    turn.record_stage(TurnActivityStage::WaitingForUser, now_ms());
                }
            }
            ConversationSnapshot {
                schema_version: RUNTIME_SNAPSHOT_SCHEMA_VERSION,
                conversation_id: conversation_id.to_string(),
                revision: entry.revision,
                phase,
                active_run_id: entry.active_run_id.clone(),
                live_turn,
                pending_interactions: pending,
                control: override_control.unwrap_or_else(|| entry.control.clone()),
                queued_messages: entry.queued_messages.iter().cloned().collect(),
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
                control: override_control.unwrap_or_default(),
                queued_messages: Vec::new(),
                background_tasks: Vec::new(),
                last_error: None,
                last_error_detail: None,
                updated_at_ms: now_ms(),
            }
        }
    }
}
