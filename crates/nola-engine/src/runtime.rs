// SPDX-License-Identifier: AGPL-3.0-only
//! Single Authoritative Rust Session, Tool & Interaction State Machine (`ConversationRuntime`).
//!
//! Converges client-side state machines onto one deterministic Rust source of truth:
//! - `InteractionHub`: per-conversation FIFO queues for `Approval`, `UserQuestion`, and
//!   `DeviceToolRequest` with `(conversation_id, request_id)` verification, expiration pruning,
//!   session-scoped grants, and atomic cancellation draining.
//! - `ConversationRuntime`: monotonic-revision `ConversationSnapshot` reducer driven by
//!   `AgentEvent` (`StreamReset`, partial-output preservation on errors, deterministic
//!   `Running -> Completed | Failed` tool transitions, canonical `meta` encoding).

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, OnceLock};

use nola_types::{now_ms, CanonicalError, PermissionProfile, ReplyAttribution, TokenUsage};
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
        } else if scope.eq_ignore_ascii_case("always") || scope.eq_ignore_ascii_case("allow_always") {
            Self::AllowAlways
        } else if scope.eq_ignore_ascii_case("session") || scope.eq_ignore_ascii_case("conversation") {
            Self::AllowSession
        } else {
            Self::AllowOnce
        }
    }

    pub fn is_allowed(self) -> bool {
        matches!(self, Self::AllowOnce | Self::AllowSession | Self::AllowAlways)
    }

    pub fn grants_session(self) -> bool {
        matches!(self, Self::AllowSession | Self::AllowAlways)
    }
}

fn default_risk_level() -> String { "normal".to_string() }
fn default_true() -> bool { true }
fn default_permission_profile() -> String { "workspace_auto".to_string() }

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
        /// The question a person answers and what the reason adds to it, in their language.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        explanation: Option<String>,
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

macro_rules! view_field {
    ($self:expr, $field:ident) => {
        match $self {
            Self::Approval { $field, .. }
            | Self::UserQuestion { $field, .. }
            | Self::DeviceTool { $field, .. } => $field,
        }
    };
}

impl PendingInteractionView {
    pub fn request_id(&self) -> &str { view_field!(self, request_id) }
    pub fn conversation_id(&self) -> &str { view_field!(self, conversation_id) }
    pub fn run_id(&self) -> Option<&str> { view_field!(self, run_id).as_deref() }
    pub fn created_at_ms(&self) -> i64 { *view_field!(self, created_at_ms) }
    pub fn expires_at_ms(&self) -> i64 { *view_field!(self, expires_at_ms) }
    /// None: a device answers it.
    pub fn person_needed(&self) -> Option<PersonNeeded> {
        match self {
            Self::Approval { .. } => Some(PersonNeeded::Approval),
            Self::UserQuestion { .. } => Some(PersonNeeded::Answer),
            Self::DeviceTool { .. } => None,
        }
    }
}

/// What a conversation waits for when only the person can go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PersonNeeded { Approval, Answer }

type PersonNeededObserver = Box<dyn Fn(&str, Option<PersonNeeded>) + Send + Sync>;

// Keep the published bool receiver API while letting Core act on the exact decision.
enum ApprovalDelivery {
    Decision(mpsc::Sender<bool>),
    Scoped(mpsc::Sender<ApprovalResolution>),
}

impl ApprovalDelivery {
    fn send(self, resolution: ApprovalResolution) -> bool {
        match self {
            Self::Decision(tx) => tx.send(resolution.is_allowed()).is_ok(),
            Self::Scoped(tx) => tx.send(resolution).is_ok(),
        }
    }
}

enum InteractionResponder {
    Approval { tool_name: String, target_key: String, tx: ApprovalDelivery },
    UserQuestion { tx: mpsc::Sender<Option<String>> },
    DeviceTool { tx: mpsc::Sender<Value> },
}

struct PendingInteractionRecord {
    view: PendingInteractionView,
    responder: InteractionResponder,
}

#[derive(Default)]
struct InteractionHubState {
    queues: BTreeMap<String, VecDeque<PendingInteractionRecord>>,
    session_grants: HashSet<(String, String, String)>,
    /// What the observer was told last.
    needed: BTreeMap<String, PersonNeeded>,
}

/// Unified, thread-safe, per-conversation FIFO hub for approvals, user questions,
/// and hybrid device-tool callbacks.
#[derive(Default)]
pub struct InteractionHub {
    state: Mutex<InteractionHubState>,
    observer: OnceLock<PersonNeededObserver>,
}

impl InteractionHub {
    pub fn new() -> Self { Self::default() }

    fn with_pruned<R>(&self, f: impl FnOnce(&mut InteractionHubState, i64) -> R) -> R {
        let now = now_ms();
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        Self::prune_expired_locked(&mut st, now);
        let result = f(&mut st, now);
        self.report_person_needed(&mut st);
        result
    }

    /// `observer` hears when a conversation begins or stops to need the person. It must
    /// return at once and must not use the hub. The first observer stays.
    pub fn observe_person_needed(&self, observer: impl Fn(&str, Option<PersonNeeded>) + Send + Sync + 'static) {
        let _ = self.observer.set(Box::new(observer));
    }

    fn report_person_needed(&self, st: &mut InteractionHubState) {
        let Some(observer) = self.observer.get() else { return };
        // The oldest request is the one on the screen.
        let needed: BTreeMap<String, PersonNeeded> = st.queues.iter()
            .filter_map(|(id, queue)| Some((id.clone(), queue.iter().find_map(|rec| rec.view.person_needed())?))).collect();
        if needed == st.needed { return; }
        for (id, need) in &needed {
            if st.needed.get(id) != Some(need) { observer(id, Some(*need)); }
        }
        for id in st.needed.keys().filter(|id| !needed.contains_key(*id)) { observer(id, None); }
        st.needed = needed;
    }

    fn grant_key(conv_id: &str, tool_name: &str, target_key: &str) -> (String, String, String) {
        (conv_id.to_string(), tool_name.to_string(), target_key.to_string())
    }

    fn default_expiry(now: i64, expires_at_ms: Option<i64>) -> i64 {
        expires_at_ms.unwrap_or_else(|| now.saturating_add(DEFAULT_INTERACTION_TTL_MS))
    }

    fn register_channel<T>(
        &self,
        conversation_id: String,
        build: impl FnOnce(i64, mpsc::Sender<T>) -> (PendingInteractionView, InteractionResponder),
    ) -> mpsc::Receiver<T> {
        let (tx, rx) = mpsc::channel();
        self.with_pruned(|st, now| {
            let (view, responder) = build(now, tx);
            st.queues
                .entry(conversation_id)
                .or_default()
                .push_back(PendingInteractionRecord { view, responder });
        });
        rx
    }

    fn partition_queue(
        queue: &mut VecDeque<PendingInteractionRecord>,
        mut pred: impl FnMut(&PendingInteractionRecord) -> bool,
    ) -> VecDeque<PendingInteractionRecord> {
        let mut drained = VecDeque::new();
        let mut kept = VecDeque::with_capacity(queue.len());
        while let Some(rec) = queue.pop_front() {
            if pred(&rec) { drained.push_back(rec); } else { kept.push_back(rec); }
        }
        *queue = kept;
        drained
    }

    fn drain_conv_matching(
        st: &mut InteractionHubState,
        conversation_id: &str,
        pred: impl FnMut(&PendingInteractionRecord) -> bool,
    ) -> VecDeque<PendingInteractionRecord> {
        let Some(queue) = st.queues.get_mut(conversation_id) else {
            return VecDeque::new();
        };
        let drained = Self::partition_queue(queue, pred);
        if queue.is_empty() {
            st.queues.remove(conversation_id);
        }
        drained
    }

    fn send_approvals(recs: VecDeque<PendingInteractionRecord>) -> usize {
        let count = recs.len();
        for rec in recs {
            if let InteractionResponder::Approval { tx, .. } = rec.responder {
                tx.send(ApprovalResolution::AllowOnce);
            }
        }
        count
    }

    fn take_matching_responder(
        &self,
        conversation_id: Option<&str>,
        request_id: &str,
        matches_kind: impl Fn(&InteractionResponder) -> bool,
    ) -> Option<InteractionResponder> {
        self.with_pruned(|st, _| {
            let is_match = |r: &PendingInteractionRecord| {
                r.view.request_id() == request_id && matches_kind(&r.responder)
            };
            let cid = match conversation_id {
                Some(cid) => cid.to_string(),
                None => st.queues.iter()
                    .find(|(_, q)| q.front().is_some_and(is_match))
                    .map(|(cid, _)| cid.clone())?,
            };
            let queue = st.queues.get_mut(&cid)?;
            if !is_match(queue.front()?) { return None; }
            let rec = queue.pop_front()?;
            if queue.is_empty() { st.queues.remove(&cid); }
            Some(rec.responder)
        })
    }

    fn prune_expired_locked(state: &mut InteractionHubState, now: i64) {
        state.queues.retain(|_, queue| {
            for rec in Self::partition_queue(queue, |r| r.view.expires_at_ms() <= now) {
                Self::notify_cancelled(rec.responder, "interaction_expired");
            }
            !queue.is_empty()
        });
    }

    fn notify_cancelled(responder: InteractionResponder, reason: &str) {
        match responder {
            InteractionResponder::Approval { tx, .. } => { tx.send(ApprovalResolution::Deny); }
            InteractionResponder::UserQuestion { tx } => { let _ = tx.send(None); }
            InteractionResponder::DeviceTool { tx } => {
                let _ = tx.send(json!({ "ok": false, "error": reason }));
            }
        }
    }

    pub fn has_session_grant(&self, conv_id: &str, tool_name: &str, target_key: &str) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).session_grants.contains(&Self::grant_key(conv_id, tool_name, target_key))
    }

    pub fn grant_session(&self, conv_id: &str, tool_name: &str, target_key: &str) {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).session_grants.insert(Self::grant_key(conv_id, tool_name, target_key));
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_approval(
        &self, request_id: String, conversation_id: String, tool_name: String,
        target_key: String, reason: String, arguments: Value, expires_at_ms: i64,
    ) -> mpsc::Receiver<bool> {
        self.register_approval_for_run(
            request_id, conversation_id, None, tool_name, target_key, reason, arguments, expires_at_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_approval_for_run(
        &self, request_id: String, conversation_id: String, run_id: Option<String>,
        tool_name: String, target_key: String, reason: String, arguments: Value, expires_at_ms: i64,
    ) -> mpsc::Receiver<bool> {
        self.register_approval_for_run_with_profile(
            request_id, conversation_id, run_id, tool_name, target_key, reason, arguments,
            expires_at_ms, PermissionProfile::WorkspaceAuto,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_approval_for_run_with_profile(
        &self, request_id: String, conversation_id: String, run_id: Option<String>,
        tool_name: String, target_key: String, reason: String, arguments: Value,
        expires_at_ms: i64, profile: PermissionProfile,
    ) -> mpsc::Receiver<bool> {
        self.register_approval_channel(
            request_id, conversation_id, run_id, tool_name, target_key, reason, arguments,
            expires_at_ms, profile, ApprovalDelivery::Decision,
        )
    }

    /// Return the user's explicit grant scope to the tool invocation that requested it.
    /// Auto-approved peers receive AllowOnce. Only the original waiter may save a grant.
    #[allow(clippy::too_many_arguments)]
    pub fn register_scoped_approval_for_run(
        &self, request_id: String, conversation_id: String, run_id: Option<String>,
        tool_name: String, target_key: String, reason: String, arguments: Value,
        expires_at_ms: i64, profile: PermissionProfile,
    ) -> mpsc::Receiver<ApprovalResolution> {
        self.register_approval_channel(
            request_id, conversation_id, run_id, tool_name, target_key, reason, arguments,
            expires_at_ms, profile, ApprovalDelivery::Scoped,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn register_approval_channel<T>(
        &self, request_id: String, conversation_id: String, run_id: Option<String>,
        tool_name: String, target_key: String, reason: String, arguments: Value,
        expires_at_ms: i64, profile: PermissionProfile,
        delivery: fn(mpsc::Sender<T>) -> ApprovalDelivery,
    ) -> mpsc::Receiver<T> {
        let meta = crate::policy::classify_approval_metadata_for_profile(
            &tool_name, &arguments, &reason, profile,
        );
        let (arguments, _) = crate::policy::approval_review_args(&tool_name, &arguments, &reason);
        self.register_channel(conversation_id.clone(), |now, tx| {
            let view = PendingInteractionView::Approval {
                request_id, conversation_id, run_id,
                tool_name: tool_name.clone(), target_key: target_key.clone(),
                reason: nola_llm::PrivacyRedactor::redact_text(&reason), arguments,
                risk_level: meta.risk_level,
                allow_session_grant: meta.allow_session_grant,
                target_preview: meta.target_preview,
                suggested_prefix: meta.suggested_prefix,
                title: None, explanation: None,
                created_at_ms: now, expires_at_ms,
            };
            (view, InteractionResponder::Approval { tool_name, target_key, tx: delivery(tx) })
        })
    }

    pub fn register_question(
        &self, request_id: String, conversation_id: String,
        question: String, options: Vec<String>, expires_at_ms: Option<i64>,
    ) -> mpsc::Receiver<Option<String>> {
        self.register_question_for_run(request_id, conversation_id, None, question, options, expires_at_ms)
    }

    pub fn register_question_for_run(
        &self, request_id: String, conversation_id: String, run_id: Option<String>,
        question: String, options: Vec<String>, expires_at_ms: Option<i64>,
    ) -> mpsc::Receiver<Option<String>> {
        self.register_channel(conversation_id.clone(), |now, tx| {
            let view = PendingInteractionView::UserQuestion {
                request_id, conversation_id, run_id, question, options,
                created_at_ms: now, expires_at_ms: Self::default_expiry(now, expires_at_ms),
            };
            (view, InteractionResponder::UserQuestion { tx })
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_device_tool(
        &self, request_id: String, conversation_id: String, tool_name: String,
        capability: String, arguments: Value, client_id: Option<String>, expires_at_ms: Option<i64>,
    ) -> mpsc::Receiver<Value> {
        self.register_device_tool_for_run(
            request_id, conversation_id, None, tool_name, capability, arguments, client_id, expires_at_ms,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_device_tool_for_run(
        &self, request_id: String, conversation_id: String, run_id: Option<String>,
        tool_name: String, capability: String, arguments: Value,
        client_id: Option<String>, expires_at_ms: Option<i64>,
    ) -> mpsc::Receiver<Value> {
        self.register_channel(conversation_id.clone(), |now, tx| {
            let view = PendingInteractionView::DeviceTool {
                request_id, conversation_id, run_id, tool_name, capability, arguments, client_id,
                created_at_ms: now, expires_at_ms: Self::default_expiry(now, expires_at_ms),
            };
            (view, InteractionResponder::DeviceTool { tx })
        })
    }

    /// Remove a specific pending interaction (e.g. when a waiter times out or cancels locally).
    pub fn remove_interaction(&self, conversation_id: &str, request_id: &str) -> bool {
        self.with_pruned(|st, _| {
            let Some(queue) = st.queues.get_mut(conversation_id) else { return false; };
            let Some(pos) = queue.iter().position(|r| r.view.request_id() == request_id) else {
                return false;
            };
            queue.remove(pos);
            if queue.is_empty() { st.queues.remove(conversation_id); }
            true
        })
    }

    /// Inspect a pending approval without removing it. Returns `(tool_name, arguments, allow_session_grant)`.
    pub fn peek_approval(&self, conversation_id: &str, request_id: &str) -> Option<(String, Value, bool)> {
        self.peek_approval_with_reason(conversation_id, request_id)
            .map(|(tool_name, arguments, _, allow_session_grant)| (tool_name, arguments, allow_session_grant))
    }

    /// Inspect a pending approval including its approval reason.
    pub fn peek_approval_with_reason(
        &self, conversation_id: &str, request_id: &str,
    ) -> Option<(String, Value, String, bool)> {
        self.with_pruned(|st, _| {
            st.queues.get(conversation_id)?.iter().find_map(|rec| match &rec.view {
                PendingInteractionView::Approval {
                    request_id: rid, tool_name, arguments, reason, allow_session_grant, ..
                } if rid == request_id => Some((
                    tool_name.clone(), arguments.clone(), reason.clone(), *allow_session_grant,
                )),
                _ => None,
            })
        })
    }

    /// Resolve an approval strictly matching BOTH `conversation_id` and `request_id`.
    pub fn resolve_approval(
        &self, conversation_id: &str, request_id: &str, resolution: ApprovalResolution,
    ) -> bool {
        let peers = self.with_pruned(|st, _| {
            let queue = st.queues.get_mut(conversation_id)?;
            let head = queue.front().filter(|r| {
                r.view.request_id() == request_id
                    && matches!(r.responder, InteractionResponder::Approval { .. })
            })?;
            if resolution.grants_session()
                && matches!(head.view, PendingInteractionView::Approval { allow_session_grant: false, .. })
            {
                return None;
            }
            let rec = queue.pop_front().expect("validated queue head");
            if queue.is_empty() { st.queues.remove(conversation_id); }
            let InteractionResponder::Approval { tool_name, target_key, tx } = rec.responder else {
                return None;
            };
            if !tx.send(resolution) { return None; }
            if !resolution.grants_session() { return Some(VecDeque::new()); }
            st.session_grants.insert(Self::grant_key(conversation_id, &tool_name, &target_key));
            // Drain & auto-approve any other queued parallel approvals matching `(tool_name, target_key)`.
            Some(Self::drain_conv_matching(st, conversation_id, |r| {
                matches!(
                    &r.view,
                    PendingInteractionView::Approval {
                        allow_session_grant: true, tool_name: ref tn, target_key: ref tk, ..
                    } if tn == &tool_name && tk == &target_key
                )
            }))
        });
        peers.map(Self::send_approvals).is_some()
    }

    /// Approve and unblock ALL currently queued pending approval requests for `conversation_id`.
    pub fn approve_all_pending(&self, conversation_id: &str) -> usize {
        let drained = self.with_pruned(|st, _| {
            Self::drain_conv_matching(st, conversation_id, |r| {
                matches!(r.responder, InteractionResponder::Approval { .. })
            })
        });
        Self::send_approvals(drained)
    }

    /// Resolve a user question strictly matching `request_id` (and optional `conversation_id`).
    pub fn resolve_question(
        &self, conversation_id: Option<&str>, request_id: &str, answer: Option<String>,
    ) -> bool {
        matches!(
            self.take_matching_responder(conversation_id, request_id, |r| {
                matches!(r, InteractionResponder::UserQuestion { .. })
            }),
            Some(InteractionResponder::UserQuestion { tx }) if tx.send(answer).is_ok()
        )
    }

    /// Resolve a device-tool request strictly matching `request_id` (and optional `conversation_id`).
    /// Parallel read-only device tools may complete out of order, so locate the matching
    /// DeviceTool anywhere in the conversation queue without relaxing FIFO for Approvals/Questions.
    pub fn resolve_device_tool(
        &self, conversation_id: Option<&str>, request_id: &str, payload: Value,
    ) -> bool {
        let responder = self.with_pruned(|st, _| {
            let is_match = |r: &PendingInteractionRecord| {
                r.view.request_id() == request_id
                    && matches!(r.responder, InteractionResponder::DeviceTool { .. })
            };
            let cid = match conversation_id {
                Some(cid) => cid.to_string(),
                None => st.queues.iter()
                    .find(|(_, q)| q.iter().any(is_match))
                    .map(|(cid, _)| cid.clone())?,
            };
            let queue = st.queues.get_mut(&cid)?;
            let pos = queue.iter().position(is_match)?;
            let rec = queue.remove(pos)?;
            if queue.is_empty() { st.queues.remove(&cid); }
            Some(rec.responder)
        });
        matches!(
            responder,
            Some(InteractionResponder::DeviceTool { tx }) if tx.send(payload).is_ok()
        )
    }

    /// Cancel & unblock pending interactions for `conversation_id`, optionally scoped to `run_id`.
    pub fn cancel_conversation_for_run(
        &self, conversation_id: &str, run_id: Option<&str>, clear_grants: bool,
    ) -> usize {
        let drained = self.with_pruned(|st, _| {
            if clear_grants {
                st.session_grants.retain(|(cid, _, _)| cid != conversation_id);
            }
            match run_id {
                None => st.queues.remove(conversation_id).unwrap_or_default(),
                Some(target) => Self::drain_conv_matching(st, conversation_id, |r| {
                    r.view.run_id() == Some(target)
                }),
            }
        });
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
        self.with_pruned(|st, _| {
            st.queues.get(conversation_id)
                .map(|q| q.iter().map(|r| r.view.clone()).collect())
                .unwrap_or_default()
        })
    }

    /// Ordered snapshot of all active pending interactions across all conversations.
    pub fn all_pending(&self) -> Vec<PendingInteractionView> {
        self.with_pruned(|st, _| {
            let mut out: Vec<PendingInteractionView> = st.queues.values()
                .flat_map(|q| q.iter().map(|r| r.view.clone()))
                .collect();
            out.sort_by_key(|v| v.created_at_ms());
            out
        })
    }

    /// Snapshot the waiting conversations once per directory, without cloning tool payloads.
    pub fn waiting_conversation_ids(&self) -> HashSet<String> {
        self.with_pruned(|st, _| {
            st.queues.iter().filter(|(_, q)| !q.is_empty()).map(|(id, _)| id.clone()).collect()
        })
    }

    pub fn conversation_needs_response(&self, conversation_id: &str) -> bool {
        self.with_pruned(|st, _| st.queues.get(conversation_id).is_some_and(|q| !q.is_empty()))
    }

    pub fn any_needs_response(&self) -> bool {
        self.with_pruned(|st, _| !st.queues.is_empty())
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
    /// Derive the authoritative activity stage strictly from Core's tool presentation category.
    pub fn from_tool_name(tool_name: &str) -> Self {
        let lower = tool_name.trim().to_ascii_lowercase();
        if lower == "computer" || lower.starts_with("computer_") {
            return Self::ControllingDesktop;
        }
        match nola_types::tool_presentation_meta(tool_name).display_category {
            "read_file" | "workspace" | "changes" | "search_tools" | "read_output" => Self::Exploring,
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

    /// Refine the semantic phase using structured shell tool arguments.
    pub fn from_tool_call(tool_name: &str, args: &Value) -> Self {
        let base = Self::from_tool_name(tool_name);
        if base != Self::RunningCommand { return base; }
        let Some(cmd) = args.get("command").and_then(Value::as_str) else { return base; };
        let lower = cmd.to_ascii_lowercase();
        let has_any = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
        if has_any(&["adb ", "/adb", "uiautomator", "screencap", "simctl "]) {
            Self::InspectingDevice
        } else if has_any(&["cargo test", "xcodebuild test", "node --test", "pytest", "vitest", "jest", "npm test"])
            || (lower.contains("gradlew ") && lower.contains("test"))
        {
            Self::Testing
        } else if has_any(&["gradlew ", "xcodebuild ", "cargo build", "cargo check", "vite build", "npm run build"])
            || (lower.contains("npm --prefix") && lower.contains("run build"))
        {
            Self::Building
        } else {
            base
        }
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
    /// Additive v2 detail: cancelled calls still use the legacy failed status.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cancelled: bool,
    pub is_error: bool,
    pub summary: String,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// How much of the turn's text and reasoning came before this call. The
    /// same units as [`ReplyProgress`], so a client can show the order of work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_end_utf16: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_end_utf16: Option<usize>,
}

impl ToolCallRecord {
    fn from_event(
        call_id: &str, name: &str, arguments: Value, status: ToolCallStatus,
        is_error: bool, summary: String, now: i64, finished: bool,
    ) -> (Self, String) {
        let (stage, title_opt, title) = tool_call_meta(name, &arguments);
        let rec = Self {
            call_id: call_id.to_string(),
            name: name.to_string(),
            arguments,
            status,
            cancelled: false,
            is_error,
            summary,
            started_at_ms: now,
            finished_at_ms: finished.then_some(now),
            stage,
            title: title_opt,
            text_end_utf16: None,
            reasoning_end_utf16: None,
        };
        (rec, title)
    }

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
        if let Some(ms) = self.finished_at_ms { record["finished_at_ms"] = json!(ms); }
        if let Some(ref s) = self.stage { record["stage"] = json!(s); }
        if let Some(ref t) = self.title { record["title"] = json!(t); }
        if self.cancelled { record["cancelled"] = json!(true); }
        if let Some(end) = self.text_end_utf16 { record["text_end_utf16"] = json!(end); }
        if let Some(end) = self.reasoning_end_utf16 { record["reasoning_end_utf16"] = json!(end); }
        if self.status != ToolCallStatus::Running {
            record["ok"] = json!(self.status == ToolCallStatus::Completed && !self.is_error);
        }
        record
    }
}

/// Offsets into the exact, unmodified strings on this snapshot. Native and
/// browser text APIs share UTF-16 units. None means no public reasoning is
/// arriving, even if the next model call is in the generic Thinking stage.
#[derive(Debug, Clone, Copy, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ReplyProgress {
    pub active_reasoning_start_utf16: Option<usize>,
    pub text_before_tools_utf16: usize,
    /// Where the last words before the tools begin. They stay the visible
    /// answer until the next words arrive; everything earlier is history.
    #[serde(default)]
    pub last_text_start_utf16: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LiveTurnSnapshot {
    #[serde(default)]
    pub reply_progress: ReplyProgress,
    pub run_id: String,
    pub model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_attribution: Option<ReplyAttribution>,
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
    fn new(run_id: String, model: String, now: i64) -> Self {
        let resolved_model = (!model.trim().is_empty()).then(|| model.clone());
        Self {
            run_id, model, resolved_model,
            execution_backend: None, reasoning_effort: None, reply_attribution: None,
            text: String::new(), reasoning: String::new(), reply_progress: ReplyProgress::default(),
            tool_calls: Vec::new(), ui_surfaces: Vec::new(), expert_replies: Vec::new(),
            compaction_notice: None, usage: TokenUsage::default(),
            stage: TurnActivityStage::Starting, stage_detail: None, step_count: 0,
            stage_timeline: vec![StageSummary {
                stage: TurnActivityStage::Starting, count: 1, started_at_ms: now, updated_at_ms: now,
            }],
            started_at_ms: now, updated_at_ms: now,
        }
    }

    fn record_stage(&mut self, stage: TurnActivityStage, now: i64, increment: bool) {
        if self.stage != stage { self.stage_detail = None; }
        self.stage = stage;
        if let Some(last) = self.stage_timeline.last_mut().filter(|l| l.stage == stage) {
            if increment { last.count = last.count.saturating_add(1); }
            last.updated_at_ms = now;
            return;
        }
        self.stage_timeline.push(StageSummary {
            stage, count: 1, started_at_ms: now, updated_at_ms: now,
        });
    }

    /// A parallel sibling can have the same stage but a different command.
    /// Re-select the title and stage together, including on a stream retry.
    fn resume_after_tool(&mut self, now: i64) {
        let (stage, detail) = self.tool_calls.iter().rev()
            .find(|tool| tool.status == ToolCallStatus::Running)
            .map(|tool| (TurnActivityStage::from_tool_call(&tool.name, &tool.arguments), tool.title.clone()))
            .unwrap_or((TurnActivityStage::Thinking, None));
        self.record_stage(stage, now, false);
        self.stage_detail = detail;
    }

    fn finalize_running_tools(&mut self, cancelled: bool, default_summary: Option<&str>, now: i64) {
        for tc in &mut self.tool_calls {
            if tc.status == ToolCallStatus::Running {
                // A missing finish cannot attest that execution succeeded.
                tc.status = ToolCallStatus::Failed;
                tc.cancelled = cancelled;
                tc.is_error = true;
                if let Some(summary) = default_summary.filter(|_| tc.summary.is_empty()) {
                    tc.summary = summary.into();
                }
                tc.finished_at_ms = Some(now);
            }
        }
    }
}

fn clip_text(s: &str, max_chars: usize) -> String {
    let trimmed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.chars().count() <= max_chars {
        trimmed
    } else {
        let head: String = trimmed.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

fn path_basename(raw: &str) -> String {
    std::path::Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| clip_text(raw, 40))
}

fn strip_url_scheme(url: &str) -> &str {
    url.trim_start_matches("https://").trim_start_matches("http://")
}

/// Produce a concise, concrete human-readable action title for a tool invocation
/// strictly from its structured tool name and arguments (never raw user prompts).
pub fn format_tool_activity_title(name: &str, args: &Value) -> String {
    // Run before the description fallback. Both fields can quote arguments.
    if matches!(name, "bash" | "shell" | "run_command" | "execute_command" | "pty_exec") {
        return nola_types::presentation::command_program_preview(args)
            .map(|program| format!("Run {program}"))
            .unwrap_or_else(|| "Run command".into());
    }
    let arg = |k: &str| args.get(k).and_then(Value::as_str);
    let arg_any = |keys: &[&str]| keys.iter().find_map(|k| arg(k));
    if let Some(desc) = arg("description").map(str::trim).filter(|s| !s.is_empty() && s.chars().count() <= 80) {
        return clip_text(desc, 64);
    }
    let file_op = |verb: &str, fallback: &str| {
        arg("path").map(|p| format!("{verb} {}", path_basename(p))).unwrap_or_else(|| fallback.into())
    };
    match name {
        "read_file" => arg("path")
            .map(|p| match args.get("page").and_then(Value::as_u64) {
                Some(pg) => format!("Read {} (p.{pg})", path_basename(p)),
                None => format!("Read {}", path_basename(p)),
            })
            .unwrap_or_else(|| "Read file".into()),
        "write_file" => file_op("Write", "Write file"),
        "edit_file" | "multi_edit_file" => file_op("Edit", "Edit file"),
        "delete_file" => file_op("Delete", "Delete file"),
        "list_dir" => file_op("List", "List workspace"),
        "bash_control" => match arg("action").unwrap_or("status") {
            "wait_any" => "Wait background jobs",
            "wait" => "Wait background job",
            "send_input" => "Send input to job",
            "kill" | "cancel" => "Stop background job",
            _ => "Check background job",
        }.into(),
        "computer" => match arg("action").unwrap_or("action") {
            "open_item" => arg("target").map(|t| format!("Open {}", path_basename(t))).unwrap_or_else(|| "Open item".into()),
            "activate_app" | "launch_app" => arg_any(&["app", "target"]).map(|a| format!("Open {}", clip_text(a, 32))).unwrap_or_else(|| "Switch app".into()),
            "click_text" => arg("text").map(|t| format!("Click \"{}\"", clip_text(t, 28))).unwrap_or_else(|| "Click text".into()),
            "find_text" => arg("text").map(|t| format!("Find \"{}\"", clip_text(t, 28))).unwrap_or_else(|| "Find text".into()),
            "click" | "double_click" | "right_click" => match (args.get("x").and_then(Value::as_i64), args.get("y").and_then(Value::as_i64)) {
                (Some(x), Some(y)) => format!("Click ({x}, {y})"),
                _ => "Click screen".into(),
            },
            "type_text" | "paste_text" => arg("text").map(|t| format!("Type \"{}\"", clip_text(t, 24))).unwrap_or_else(|| "Type text".into()),
            "press_key" | "hotkey" => arg_any(&["key", "keys"]).map(|k| format!("Press {}", clip_text(k, 24))).unwrap_or_else(|| "Press key".into()),
            "screenshot" => "Capture screen".into(),
            "scroll" => "Scroll screen".into(),
            other => format!("Desktop {other}"),
        },
        "git" => arg_any(&["subcommand", "action", "command"]).map(|s| format!("Git {}", clip_text(s, 36))).unwrap_or_else(|| "Git operation".into()),
        "web_search" => arg("query").map(|q| format!("Search \"{}\"", clip_text(q, 42))).unwrap_or_else(|| "Search web".into()),
        "web_fetch" => arg("url").map(|u| format!("Fetch {}", clip_text(strip_url_scheme(u), 42))).unwrap_or_else(|| "Fetch page".into()),
        "tool_search" => arg("query").map(|q| format!("Find tools: {}", clip_text(q, 36))).unwrap_or_else(|| "Find tools".into()),
        "grep" => arg("pattern").map(|p| format!("Grep \"{}\"", clip_text(p, 40))).unwrap_or_else(|| "Search code".into()),
        "glob" => arg("pattern").map(|p| format!("Glob {}", clip_text(p, 40))).unwrap_or_else(|| "Find files".into()),
        "spawn_agent" | "delegate_expert" => {
            let role = arg_any(&["expert_name", "expert", "role"]).unwrap_or("subagent");
            match arg_any(&["prompt", "task"]).filter(|p| !p.is_empty()) {
                Some(prompt) => format!("Delegate @{role}: {}", clip_text(prompt, 40)),
                None => format!("Delegate @{role}"),
            }
        }
        "task_control" => {
            let action = arg("action").unwrap_or("status");
            match arg("task_id").filter(|t| !t.is_empty()) {
                Some(tid) => format!("Subagent {action} {}", clip_text(tid, 16)),
                None => format!("Subagent {action}"),
            }
        }
        "set_workspace" => arg_any(&["path", "workspace_root"])
            .map(|p| format!("Switch workspace to {}", path_basename(p)))
            .unwrap_or_else(|| "Switch workspace".into()),
        "list_experts" => "List saved experts".into(),
        _ if name.starts_with("memory_") => arg("query")
            .map(|q| format!("Recall \"{}\"", clip_text(q, 36)))
            .unwrap_or_else(|| format!("Memory {}", name.trim_start_matches("memory_"))),
        _ if name.starts_with("browser_") || name.starts_with("chrome_native_") => match arg("url") {
            Some(u) => format!("Open {}", clip_text(strip_url_scheme(u), 40)),
            None => format!(
                "Browser {}",
                name.trim_start_matches("chrome_native_").trim_start_matches("browser_").replace('_', " ")
            ),
        },
        _ => name.to_string(),
    }
}

/// Extract a concise headline from streaming model reasoning.
pub fn extract_reasoning_headline(reasoning: &str) -> Option<String> {
    let trimmed = reasoning.trim();
    if trimmed.is_empty() { return None; }
    let candidate = trimmed.lines().rev().find_map(|line| {
        let l = line.trim();
        if l.starts_with("**") && l.ends_with("**") && l.len() > 4 {
            Some(l.trim_matches('*').trim())
        } else if l.starts_with('#') {
            let h = l.trim_start_matches('#').trim();
            (!h.is_empty()).then_some(h)
        } else {
            None
        }
    });
    let raw = candidate.unwrap_or_else(|| {
        trimmed.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim()
    });
    let clean = raw.trim_start_matches(['-', '*', '•', '>', '#']).trim();
    let mut headline = String::new();
    let mut space = false;
    let mut count = 0;
    for ch in clean.split("**").flat_map(str::chars) {
        if ch.is_whitespace() { space = count > 0; continue; }
        if space { headline.push(' '); count += 1; space = false; }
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

/// Persisted + live control plane state for a conversation.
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
            draft_text: String::new(), draft_attachments: Vec::new(), draft_experts: Vec::new(),
            permission_profile: default_permission_profile(),
            plan_mode: false, projection_cursor: 0,
            model_override: None, reasoning_effort: None,
            active_toolset_ids: Vec::new(), updated_at_ms: 0,
        }
    }
}

/// Compact, client-agnostic summary of a background task attached to a conversation snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundTaskSummary {
    pub id: String,
    pub title: String,
    pub role: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_check_number: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment: Option<crate::verify_gate::WorkerAssignment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_by_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_source: Option<String>,
    /// The remote agent is waiting for its coordinator, not a UI prompt.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting_for_coordinator: bool,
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
    /// State, tone and progress in the language of the reader. Clients show it as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<serde_json::Value>,
}

/// A user message queued on an active conversation turn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueuedMessageItem {
    pub id: String,
    pub content: String,
    /// `"queue"` (FIFO after current turn) or `"steer"` (promote to front & interrupt active turn).
    pub mode: String,
    pub created_at_ms: i64,
    /// Set while the host sends this message when its turn comes. Without it the
    /// message waits for a client, or for the person after a reply that broke off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_send: Option<HostSend>,
    /// Why the host could not send it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<CanonicalError>,
}

/// The client that queued a message. The host sends it later with the same
/// rights and asks for approvals in the same language.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostSend {
    pub locale: String,
    pub paired_mobile: bool,
    pub local_trust: bool,
    /// The agent chosen on that client, where the conversation does not name one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub execution_backend: Option<String>,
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
    /// Public lease projection read from the same store as the control state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<Value>,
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

/// Classify a successful engine return after the host has compiled visible UI.
/// Tool calls and reasoning alone do not constitute a completed answer.
pub fn turn_completion_status(
    cancelled: bool, stop_reason: Option<&str>, text: &str, has_non_text_output: bool,
) -> &'static str {
    if cancelled {
        "cancelled"
    } else if stop_reason.is_some() || (text.trim().is_empty() && !has_non_text_output) {
        "incomplete"
    } else {
        "completed"
    }
}

/// Deterministic artifact produced when a turn completes, fails, or is cancelled.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompletedTurnArtifact {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_progress: Option<ReplyProgress>,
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
    /// Canonical JSON `meta` block preserving reasoning + tool calls for message persistence.
    pub fn to_canonical_meta(&self) -> Value {
        let mut obj = serde_json::Map::new();
        if let Some(progress) = self.reply_progress {
            obj.insert("reply_progress".into(), json!(progress));
        }
        if !self.reasoning.trim().is_empty() {
            obj.insert("reasoning".into(), Value::String(self.reasoning.clone()));
            obj.insert("thinking".into(), Value::String(self.reasoning.clone()));
        }
        if !self.tool_calls.is_empty() { obj.insert("tool_calls".into(), json!(self.tool_calls)); }
        if !self.ui_surfaces.is_empty() { obj.insert("ui_surfaces".into(), Value::Array(self.ui_surfaces.clone())); }
        if !self.expert_replies.is_empty() { obj.insert("expert_replies".into(), Value::Array(self.expert_replies.clone())); }
        if self.cancelled { obj.insert("cancelled".into(), Value::Bool(true)); }
        if let Some(ref err) = self.error { obj.insert("error".into(), Value::String(err.clone())); }
        Value::Object(obj)
    }
}

/// The owning model loop is the only strong holder between submissions. A late
/// command can never be delivered to a later turn, including after a panic.
pub(crate) struct TurnGuidance {
    store: nola_store::Store,
    path: Option<std::path::PathBuf>,
    pending: Mutex<Option<Vec<String>>>,
}

impl TurnGuidance {
    pub(crate) fn has_pending(&self) -> bool {
        self.pending.lock().is_ok_and(|q| q.as_ref().is_some_and(|items| !items.is_empty()))
    }

    pub(crate) fn before_step(&self, last_step: bool) -> Vec<String> {
        let Ok(mut slot) = self.pending.lock() else { return Vec::new() };
        if last_step { slot.take().unwrap_or_default() }
        else { slot.as_mut().map(std::mem::take).unwrap_or_default() }
    }

    /// Admission and the final "no more work" decision share one lock.
    pub(crate) fn continue_or_close(&self) -> bool {
        let Ok(mut slot) = self.pending.lock() else { return false };
        if slot.as_ref().is_some_and(|queue| !queue.is_empty()) { return true; }
        *slot = None;
        false
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum GuidanceAdmission { Accepted, Unavailable, Full }

mod message_queue;
pub use message_queue::MessageQueue;

struct ConversationEntry {
    guidance: std::sync::Weak<TurnGuidance>,
    revision: u64,
    phase: ConversationPhase,
    active_run_id: Option<String>,
    cancel_flag: Option<Arc<AtomicBool>>,
    turn_slot_owner: Option<Arc<AtomicBool>>,
    live_turn: Option<LiveTurnSnapshot>,
    committed_text_len: usize,
    committed_reasoning_len: usize,
    reasoning_utf16_len: usize,
    control: ConversationControlState,
    // Standalone engine users keep an in-process queue. Nola hosts use the
    // same MessageQueue in a Store transaction scoped to their database.
    queue: MessageQueue,
    last_error: Option<String>,
    last_error_detail: Option<CanonicalError>,
    updated_at_ms: i64,
}

impl ConversationEntry {
    fn new() -> Self {
        Self {
            revision: 0, phase: ConversationPhase::Idle,
            guidance: std::sync::Weak::new(),
            active_run_id: None, cancel_flag: None, turn_slot_owner: None, live_turn: None,
            committed_text_len: 0, committed_reasoning_len: 0, reasoning_utf16_len: 0,
            control: ConversationControlState::default(), queue: MessageQueue::default(),
            last_error: None, last_error_detail: None, updated_at_ms: now_ms(),
        }
    }

    fn is_active(&self) -> bool {
        self.turn_slot_owner.is_some() || self.cancel_flag.is_some() || self.active_run_id.is_some()
    }

    fn touch(&mut self) {
        self.revision = self.revision.saturating_add(1);
        self.updated_at_ms = now_ms();
    }

    fn queued_vec(&self) -> Vec<QueuedMessageItem> {
        self.queue.messages()
    }

    /// Empty means "send now only while idle". A delayed click must never
    /// cancel a different turn that started after the client rendered it.
    fn matches_queue_target(&self, expected_run_id: Option<&str>) -> bool {
        match expected_run_id {
            None => true, // Existing v2 clients do not send this precondition.
            Some("") => !self.is_active(),
            Some(run) => self.active_run_id.as_deref() == Some(run),
        }
    }

    fn owns_slot(&self, cancel: &Arc<AtomicBool>) -> bool {
        self.turn_slot_owner.as_ref().is_some_and(|token| Arc::ptr_eq(token, cancel))
    }

    /// Set the exact owner's token while the conversation lock is held.
    fn mark_cancel(&mut self) -> bool {
        if matches!(self.phase, ConversationPhase::Running | ConversationPhase::WaitingInteraction) {
            self.phase = ConversationPhase::Cancelling;
            self.touch();
        }
        self.cancel_flag.as_ref().or(self.turn_slot_owner.as_ref()).is_some_and(|flag| {
            flag.store(true, Ordering::SeqCst);
            true
        })
    }

    fn try_reserve(&mut self, cancel_flag: Arc<AtomicBool>) -> bool {
        if self.is_active() { return false; }
        self.turn_slot_owner = Some(Arc::clone(&cancel_flag));
        self.cancel_flag = Some(cancel_flag);
        true
    }
}

fn tool_call_meta(name: &str, arguments: &Value) -> (Option<String>, Option<String>, String) {
    let stage = nola_types::classify_tool_execution_stage(name, arguments).to_string();
    let title = format_tool_activity_title(name, arguments);
    (Some(stage), (!title.is_empty()).then_some(title.clone()), title)
}

fn reasoning_scan_slice(reasoning: &str, has_detail: bool) -> Option<&str> {
    if reasoning.len() <= 1024 { return Some(reasoning); }
    let mut start = reasoning.len() - 1024;
    while start < reasoning.len() && !reasoning.is_char_boundary(start) { start += 1; }
    if let Some(rel_nl) = reasoning[start..].find('\n') {
        Some(&reasoning[start + rel_nl + 1..])
    } else if !has_detail {
        Some(reasoning)
    } else {
        None
    }
}

/// Where the live state of a conversation is. `state` changes when a run starts or ends or something
/// waits for an answer, `revision` also with every piece of the reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LivePosition {
    pub state: u64,
    pub revision: u64,
    pub bytes: usize,
}

/// Process-wide authoritative runtime managing conversation lifecycles, tool states,
/// stream resets, and pending interactions.
pub struct ConversationRuntime {
    interactions: Arc<InteractionHub>,
    conversations: Mutex<BTreeMap<String, ConversationEntry>>,
}

impl Default for ConversationRuntime {
    fn default() -> Self { Self::new() }
}

impl ConversationRuntime {
    pub fn new() -> Self {
        Self {
            interactions: Arc::new(InteractionHub::new()),
            conversations: Mutex::new(BTreeMap::new()),
        }
    }

    pub fn interactions(&self) -> Arc<InteractionHub> { Arc::clone(&self.interactions) }

    fn lock_convs(&self) -> MutexGuard<'_, BTreeMap<String, ConversationEntry>> {
        self.conversations.lock().unwrap_or_else(|e| e.into_inner())
    }

    const MAX_IDLE_CONVERSATIONS: usize = 256;

    fn evict_idle_conversations_locked(map: &mut BTreeMap<String, ConversationEntry>, keep_id: &str) {
        if map.len() <= Self::MAX_IDLE_CONVERSATIONS {
            return;
        }
        let mut idle: Vec<(i64, String)> = map
            .iter()
            .filter(|(id, e)| {
                id.as_str() != keep_id
                    && !e.is_active()
                    && e.live_turn.is_none()
                    && e.queued_vec().is_empty()
            })
            .map(|(id, e)| (e.updated_at_ms, id.clone()))
            .collect();
        let excess = map.len().saturating_sub(Self::MAX_IDLE_CONVERSATIONS);
        if idle.is_empty() || excess == 0 {
            return;
        }
        idle.sort_by_key(|(ts, _)| *ts);
        for (_, id) in idle.into_iter().take(excess) {
            map.remove(&id);
        }
    }

    fn entry_mut<'a>(
        map: &'a mut BTreeMap<String, ConversationEntry>,
        conversation_id: &str,
    ) -> &'a mut ConversationEntry {
        if !map.contains_key(conversation_id) {
            Self::evict_idle_conversations_locked(map, conversation_id);
            map.insert(conversation_id.to_string(), ConversationEntry::new());
        }
        map.get_mut(conversation_id).expect("inserted entry")
    }

    fn mutate_live_turn(&self, conversation_id: &str, f: impl FnOnce(&mut LiveTurnSnapshot)) -> u64 {
        let mut map = self.lock_convs();
        let entry = Self::entry_mut(&mut map, conversation_id);
        if let Some(ref mut turn) = entry.live_turn {
            f(turn);
            turn.updated_at_ms = now_ms();
        }
        entry.touch();
        entry.revision
    }

    fn mutate_queue<R>(
        &self,
        conversation_id: &str,
        default: R,
        f: impl FnOnce(&mut ConversationEntry) -> (R, bool),
    ) -> (R, Vec<QueuedMessageItem>) {
        let mut map = self.lock_convs();
        let Some(entry) = map.get_mut(conversation_id) else {
            return (default, Vec::new());
        };
        let (res, changed) = f(entry);
        if changed { entry.touch(); }
        (res, entry.queued_vec())
    }

    /// Atomically reserve an exclusive turn slot for `conversation_id`.
    pub fn try_reserve_turn(&self, conversation_id: &str, cancel_flag: Arc<AtomicBool>) -> bool {
        let mut map = self.lock_convs();
        Self::entry_mut(&mut map, conversation_id).try_reserve(cancel_flag)
    }

    /// Reserve the turn slot, waiting briefly (up to `max_wait`) if the previous turn is cancelling.
    pub fn try_reserve_turn_wait_if_cancelling(
        &self, conversation_id: &str, cancel_flag: Arc<AtomicBool>, max_wait: std::time::Duration,
    ) -> bool {
        let deadline = std::time::Instant::now() + max_wait;
        loop {
            let is_cancelling = {
                let mut map = self.lock_convs();
                let entry = Self::entry_mut(&mut map, conversation_id);
                if entry.try_reserve(Arc::clone(&cancel_flag)) { return true; }
                entry.phase == ConversationPhase::Cancelling
                    || entry.cancel_flag.as_ref().is_some_and(|f| f.load(Ordering::Relaxed))
                    || entry.turn_slot_owner.as_ref().is_some_and(|f| f.load(Ordering::Relaxed))
                    || (entry.turn_slot_owner.is_some() && entry.live_turn.is_none())
            };
            if !is_cancelling || std::time::Instant::now() >= deadline { return false; }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }

    /// Release a previously reserved turn slot (typically from an RAII guard on exit/panic).
    pub fn release_turn_slot(&self, conversation_id: &str, cancel_flag: &Arc<AtomicBool>) {
        let aborted_run_id = {
            let mut map = self.lock_convs();
            let Some(entry) = map.get_mut(conversation_id) else { return; };
            let owns_slot = entry.owns_slot(cancel_flag);
            let owns_cancel = entry.cancel_flag.as_ref().is_some_and(|f| Arc::ptr_eq(f, cancel_flag));
            if !owns_slot && !owns_cancel { return; }
            if owns_slot {
                entry.queue.settle_turn(false);
                entry.turn_slot_owner = None;
            }
            if owns_cancel || (owns_slot && entry.cancel_flag.is_none()) {
                if owns_cancel { entry.cancel_flag = None; }
                let run_id = entry.active_run_id.take();
                if let Some(mut turn) = entry.live_turn.take() {
                    turn.finalize_running_tools(false, Some("interrupted by turn abort"), now_ms());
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
            self.interactions.cancel_conversation_for_run(conversation_id, Some(&run_id), false);
        }
    }

    pub fn is_conversation_active(&self, conversation_id: &str) -> bool {
        self.lock_convs().get(conversation_id).is_some_and(ConversationEntry::is_active)
    }

    pub fn active_conversation_ids(&self) -> Vec<String> {
        self.lock_convs().iter().filter_map(|(id, e)| e.is_active().then(|| id.clone())).collect()
    }

    pub fn active_run_count(&self) -> usize {
        self.lock_convs().values().filter(|e| e.is_active()).count()
    }

    /// Identity of everything the activity surfaces show that lives only in this
    /// process: active turns, their phases and pending interactions. Derived on
    /// read, so no mutation path can forget to publish it.
    pub fn activity_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for pending in self.interactions.all_pending() {
            pending.request_id().hash(&mut hasher);
        }
        for id in self.active_conversation_ids() {
            id.hash(&mut hasher);
            std::mem::discriminant(&self.phase(&id)).hash(&mut hasher);
        }
        hasher.finish()
    }

    pub fn cancel_flag_for(&self, conversation_id: &str) -> Option<Arc<AtomicBool>> {
        let map = self.lock_convs();
        let entry = map.get(conversation_id)?;
        entry.cancel_flag.clone().or_else(|| entry.turn_slot_owner.clone())
    }

    /// Only the top-level, interactive model loop with the registered turn's
    /// cancellation token may receive instructions. External CLIs never bind.
    pub(crate) fn attach_guidance(
        &self, store: &nola_store::Store, conversation_id: &str, cancel: &Arc<AtomicBool>,
    ) -> Option<Arc<TurnGuidance>> {
        let path = store.database_path().ok().flatten();
        let mut map = self.lock_convs();
        let entry = map.get_mut(conversation_id)?;
        if entry.active_run_id.is_none() || cancel.load(Ordering::Acquire)
            || !entry.cancel_flag.as_ref().is_some_and(|f| Arc::ptr_eq(f, cancel))
            || entry.guidance.upgrade().is_some() { return None; }
        let inbox = Arc::new(TurnGuidance {
            store: store.clone(), path, pending: Mutex::new(Some(Vec::new())),
        });
        entry.guidance = Arc::downgrade(&inbox);
        Some(inbox)
    }

    pub fn offer_guidance(
        &self, store: &nola_store::Store, conversation_id: &str, run_id: &str, text: &str,
    ) -> GuidanceAdmission {
        use GuidanceAdmission::*;
        let text = text.trim();
        if text.is_empty() { return Unavailable; }
        let path = store.database_path().ok().flatten();
        let map = self.lock_convs();
        let Some(entry) = map.get(conversation_id) else { return Unavailable };
        if entry.active_run_id.as_deref() != Some(run_id)
            || entry.cancel_flag.as_ref().is_none_or(|f| f.load(Ordering::Acquire)) { return Unavailable; }
        let Some(inbox) = entry.guidance.upgrade() else { return Unavailable };
        if !store.ptr_eq(&inbox.store) && (path.is_none() || path != inbox.path) { return Unavailable; }
        let Ok(mut slot) = inbox.pending.lock() else { return Unavailable };
        let Some(queue) = slot.as_mut() else { return Unavailable };
        if queue.len() >= 16 || text.len().saturating_add(queue.iter().map(String::len).sum()) > 32 * 1024 {
            return Full;
        }
        queue.push(text.to_owned());
        Accepted
    }

    /// Start a new turn on `conversation_id`, binding a cooperative cancellation flag.
    pub fn begin_turn(
        &self, conversation_id: &str, run_id: String, model: String, cancel_flag: Arc<AtomicBool>,
    ) -> u64 {
        let now = now_ms();
        let mut map = self.lock_convs();
        if cancel_flag.load(Ordering::SeqCst) {
            match map.get(conversation_id) {
                None => return 0,
                Some(e) if e.turn_slot_owner.as_ref().is_some_and(|f| !Arc::ptr_eq(f, &cancel_flag))
                    || e.cancel_flag.as_ref().is_some_and(|f| !Arc::ptr_eq(f, &cancel_flag)) =>
                {
                    return e.revision;
                }
                Some(_) => {}
            }
        }
        let entry = Self::entry_mut(&mut map, conversation_id);
        entry.phase = if cancel_flag.load(Ordering::Acquire) {
            ConversationPhase::Cancelling
        } else {
            ConversationPhase::Running
        };
        entry.guidance = std::sync::Weak::new();
        entry.active_run_id = Some(run_id.clone());
        entry.cancel_flag = Some(cancel_flag);
        entry.last_error = None;
        entry.last_error_detail = None;
        entry.committed_text_len = 0;
        entry.committed_reasoning_len = 0;
        entry.reasoning_utf16_len = 0;
        entry.live_turn = Some(LiveTurnSnapshot::new(run_id, model, now));
        entry.touch();
        entry.revision
    }

    /// Attach or update authoritative execution routing and attribution metadata on the active turn.
    pub fn set_turn_routing(
        &self, conversation_id: &str, execution_backend: Option<String>,
        reasoning_effort: Option<String>, reply_attribution: Option<ReplyAttribution>,
    ) {
        let mut map = self.lock_convs();
        let Some(entry) = map.get_mut(conversation_id) else { return; };
        let Some(ref mut turn) = entry.live_turn else { return; };
        let non_empty = |opt: Option<String>| opt.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if let Some(backend) = non_empty(execution_backend) { turn.execution_backend = Some(backend); }
        if let Some(effort) = non_empty(reasoning_effort) { turn.reasoning_effort = Some(effort); }
        if let Some(attr) = reply_attribution {
            if let Some(ref model_id) = attr.model_id {
                if !model_id.trim().is_empty() { turn.resolved_model = Some(model_id.clone()); }
            }
            turn.reply_attribution = Some(attr);
        }
        turn.updated_at_ms = now_ms();
        entry.touch();
    }

    /// Deterministically reduce an `AgentEvent` into the conversation's live state.
    pub fn apply_event(&self, conversation_id: &str, event: &AgentEvent) -> u64 {
        let now = now_ms();
        let mut map = self.lock_convs();
        let entry = Self::entry_mut(&mut map, conversation_id);
        match event {
            AgentEvent::SessionStarted { model, .. } => {
                if let Some(ref mut turn) = entry.live_turn {
                    if !model.is_empty() {
                        turn.model = model.clone();
                        turn.resolved_model = Some(model.clone());
                    }
                }
                if entry.phase == ConversationPhase::Idle { entry.phase = ConversationPhase::Running; }
            }
            AgentEvent::StreamReset => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.text.truncate(entry.committed_text_len.min(turn.text.len()));
                    turn.reasoning.truncate(entry.committed_reasoning_len.min(turn.reasoning.len()));
                    entry.reasoning_utf16_len = turn.reasoning.encode_utf16().count();
                    turn.reply_progress.active_reasoning_start_utf16 = None;
                    turn.resume_after_tool(now);
                }
            }
            AgentEvent::TextDelta { delta } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.text.push_str(delta);
                    if !delta.trim().is_empty() {
                        turn.reply_progress.active_reasoning_start_utf16 = None;
                        turn.record_stage(TurnActivityStage::Responding, now, false);
                    }
                }
            }
            AgentEvent::ReasoningDelta { delta } => {
                if let Some(ref mut turn) = entry.live_turn {
                    if turn.reply_progress.active_reasoning_start_utf16.is_none() && !delta.trim().is_empty() {
                        turn.reply_progress.active_reasoning_start_utf16 = Some(entry.reasoning_utf16_len);
                    }
                    entry.reasoning_utf16_len += delta.encode_utf16().count();
                    turn.reasoning.push_str(delta);
                    if turn.reply_progress.active_reasoning_start_utf16.is_some() && !delta.is_empty() {
                        turn.record_stage(TurnActivityStage::Thinking, now, false);
                        let current = turn.reasoning.get(entry.committed_reasoning_len..).unwrap_or_default();
                        let should_scan = turn.stage_detail.is_none()
                            || delta.contains('\n')
                            || delta.contains("**")
                            || current.len() <= 512;
                        if should_scan {
                            if let Some(headline) = reasoning_scan_slice(current, turn.stage_detail.is_some())
                                .and_then(extract_reasoning_headline)
                            {
                                turn.stage_detail = Some(headline);
                            }
                        }
                    }
                }
            }
            // Only delegated tasks show the progress of a hosted agent.
            AgentEvent::HostedToolStarted { .. } | AgentEvent::ModelRetry(_) => {}
            AgentEvent::ToolStarted { call_id, name, arguments } => {
                if let Some(ref mut turn) = entry.live_turn {
                    if let Some(existing) = turn.tool_calls.iter_mut().find(|t| t.call_id == *call_id) {
                        if existing.arguments.is_null() {
                            let (stage, title_opt, _) = tool_call_meta(name, arguments);
                            existing.arguments = arguments.clone();
                            existing.stage = stage;
                            existing.title = title_opt;
                            entry.touch();
                        }
                        return entry.revision;
                    }
                    let (rec, title) = ToolCallRecord::from_event(
                        call_id, name, arguments.clone(), ToolCallStatus::Running, false, String::new(), now, false,
                    );
                    turn.tool_calls.push(rec);
                    turn.step_count = turn.step_count.saturating_add(1);
                    turn.record_stage(TurnActivityStage::from_tool_call(name, arguments), now, true);
                    turn.stage_detail = Some(title);
                }
            }
            AgentEvent::ToolFinished { call_id, name, is_error, summary, cancelled, .. } => {
                if let Some(ref mut turn) = entry.live_turn {
                    let status = if *is_error { ToolCallStatus::Failed } else { ToolCallStatus::Completed };
                    if let Some(existing) = turn.tool_calls.iter_mut().find(|t| t.call_id == *call_id) {
                        if existing.status != ToolCallStatus::Running { return entry.revision; }
                        existing.status = status;
                        existing.cancelled = *cancelled;
                        existing.is_error = *is_error;
                        existing.summary = summary.clone();
                        existing.finished_at_ms = Some(now);
                    } else {
                        let (mut rec, _) = ToolCallRecord::from_event(
                            call_id, name, Value::Null, status, *is_error, summary.clone(), now, true,
                        );
                        rec.cancelled = *cancelled;
                        turn.tool_calls.push(rec);
                        turn.step_count = turn.step_count.saturating_add(1);
                    }
                    turn.resume_after_tool(now);
                }
            }
            AgentEvent::Compacted { tokens_before, tokens_after, .. } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.compaction_notice = Some(format!(
                        "Context compacted: {tokens_before} -> {tokens_after} tokens"
                    ));
                }
            }
            AgentEvent::TurnCompleted { usage, .. } => {
                if let Some(ref mut turn) = entry.live_turn {
                    turn.reply_progress.active_reasoning_start_utf16 = None;
                    turn.usage = usage.clone();
                }
            }
        }
        if let Some(ref mut turn) = entry.live_turn {
            if matches!(event, AgentEvent::ToolStarted { .. } | AgentEvent::ToolFinished { .. }) {
                turn.reply_progress.active_reasoning_start_utf16 = None;
                // Checkpoint both the retry boundary and the display boundary
                // once per tool batch. Parallel siblings do not rescan text.
                if let Some(suffix) = turn.text.get(entry.committed_text_len..) {
                    if !suffix.trim().is_empty() {
                        turn.reply_progress.last_text_start_utf16 = turn.reply_progress.text_before_tools_utf16;
                    }
                    turn.reply_progress.text_before_tools_utf16 += suffix.encode_utf16().count();
                } else {
                    turn.reply_progress.text_before_tools_utf16 = turn.text.encode_utf16().count();
                }
                entry.committed_text_len = turn.text.len();
                entry.committed_reasoning_len = turn.reasoning.len();
                // A call keeps the place where it was first seen.
                if let Some(call) = turn.tool_calls.last_mut().filter(|call| call.text_end_utf16.is_none()) {
                    call.text_end_utf16 = Some(turn.reply_progress.text_before_tools_utf16);
                    call.reasoning_end_utf16 = Some(entry.reasoning_utf16_len);
                }
            }
            turn.updated_at_ms = now;
        }
        entry.touch();
        entry.revision
    }

    pub fn record_ui_surface(&self, conversation_id: &str, surface: Value) -> u64 {
        self.mutate_live_turn(conversation_id, |turn| {
            if let Some(sid) = surface.pointer("/identity/surface_id").and_then(Value::as_str) {
                turn.ui_surfaces.retain(|existing| {
                    existing.pointer("/identity/surface_id").and_then(Value::as_str) != Some(sid)
                });
            }
            turn.ui_surfaces.push(surface);
        })
    }

    pub fn record_expert_reply(&self, conversation_id: &str, reply: Value) -> u64 {
        self.mutate_live_turn(conversation_id, |turn| turn.expert_replies.push(reply))
    }

    /// Request cooperative cancellation for `conversation_id`, immediately unblocking pending waits.
    pub fn request_cancel(&self, conversation_id: &str) -> bool {
        self.cancel_if_owned(conversation_id, None)
    }

    /// A late control frame must never cancel the next turn in the conversation.
    pub fn request_cancel_run(&self, conversation_id: &str, run_id: &str) -> bool {
        self.cancel_if_owned(conversation_id, Some(run_id))
    }

    fn cancel_if_owned(&self, conversation_id: &str, expected: Option<&str>) -> bool {
        let flag_set = {
            let mut map = self.lock_convs();
            let entry = map.get_mut(conversation_id);
            if expected.is_some() && entry.as_ref().and_then(|e| e.active_run_id.as_deref()) != expected {
                return false;
            }
            entry.is_some_and(ConversationEntry::mark_cancel)
        };
        let unblocked = self.interactions.cancel_conversation_for_run(conversation_id, expected, false);
        flag_set || unblocked > 0
    }

    fn finish_turn_inner(
        &self, conversation_id: &str, final_text: Option<&str>,
        usage: Option<TokenUsage>, cancelled: bool, error: Option<CanonicalError>,
    ) -> Option<CompletedTurnArtifact> {
        let now = now_ms();
        let artifact = {
            let mut map = self.lock_convs();
            let entry = map.get_mut(conversation_id)?;
            let mut turn = entry.live_turn.take()?;
            // A stop can be accepted after the provider returns. Decide once,
            // under the same lock as cancel_if_owned, before clearing ownership.
            let cancelled = cancelled
                || entry.cancel_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Acquire))
                || error.as_ref().is_some_and(|e| e.category == nola_types::ErrorCategory::Cancelled);
            let error = error.filter(|_| !cancelled);
            let is_err = error.is_some();
            let error_message = error.as_ref().map(|e| e.user_message.clone());
            turn.finalize_running_tools(
                cancelled, is_err.then_some("interrupted by turn error"), now,
            );
            let final_text = final_text.filter(|s| !s.is_empty());
            let prefix = turn.text.get(..entry.committed_text_len).unwrap_or_default();
            // A provider may replace the complete stream on commit. Only
            // fold a preamble when the persisted content has that exact prefix.
            let reply_progress = (!cancelled && !is_err && !prefix.trim().is_empty()
                && final_text.unwrap_or(&turn.text).strip_prefix(prefix)
                    .is_some_and(|s| turn.reply_progress.last_text_start_utf16 > 0 || !s.trim().is_empty()))
                .then_some(ReplyProgress { active_reasoning_start_utf16: None, ..turn.reply_progress });
            let text = final_text.map(ToString::to_string).unwrap_or(turn.text);
            entry.phase = if is_err { ConversationPhase::Failed } else { ConversationPhase::Idle };
            entry.active_run_id = None;
            entry.cancel_flag = None;
            entry.last_error = error_message.clone();
            entry.last_error_detail = error;
            entry.touch();
            CompletedTurnArtifact {
                run_id: turn.run_id, text, reasoning: turn.reasoning, reply_progress, tool_calls: turn.tool_calls,
                ui_surfaces: turn.ui_surfaces, expert_replies: turn.expert_replies,
                usage: usage.unwrap_or(turn.usage), cancelled, error: error_message,
            }
        };
        self.interactions.cancel_conversation_for_run(conversation_id, Some(&artifact.run_id), false);
        Some(artifact)
    }

    pub fn finish_turn_ok(
        &self, conversation_id: &str, final_text: &str, usage: TokenUsage, cancelled: bool,
    ) -> Option<CompletedTurnArtifact> {
        self.finish_turn_inner(conversation_id, Some(final_text), Some(usage), cancelled, None)
    }

    pub fn finish_turn_error(&self, conversation_id: &str, error_message: String) -> Option<CompletedTurnArtifact> {
        self.finish_turn_error_canonical(conversation_id, CanonicalError::from_code("turn_failed", error_message))
    }

    pub fn finish_turn_error_canonical(
        &self, conversation_id: &str, error: CanonicalError,
    ) -> Option<CompletedTurnArtifact> {
        self.finish_turn_inner(conversation_id, None, None, false, Some(error))
    }

    /// Delete all runtime state, cancel any active run, and drain all pending interactions/grants.
    pub fn delete_conversation(&self, conversation_id: &str) {
        let flags = self.lock_convs().remove(conversation_id).map(|e| (e.cancel_flag, e.turn_slot_owner));
        if let Some((flag, slot_flag)) = flags {
            for f in [flag, slot_flag].into_iter().flatten() { f.store(true, Ordering::SeqCst); }
        }
        self.interactions.cancel_conversation(conversation_id, true);
    }

    /// Replace the control plane state for `conversation_id` and bump revision if it changed.
    pub fn set_control_state(&self, conversation_id: &str, mut control: ConversationControlState) -> u64 {
        let mut map = self.lock_convs();
        let entry = Self::entry_mut(&mut map, conversation_id);
        if control.updated_at_ms == 0 { control.updated_at_ms = now_ms(); }
        if entry.control != control {
            entry.control = control;
            entry.touch();
        }
        entry.revision
    }

    /// Mutate the control plane state in place and bump revision.
    pub fn update_control_state<F>(&self, conversation_id: &str, f: F) -> (u64, ConversationControlState)
    where
        F: FnOnce(&mut ConversationControlState),
    {
        let mut map = self.lock_convs();
        let entry = Self::entry_mut(&mut map, conversation_id);
        f(&mut entry.control);
        entry.control.updated_at_ms = now_ms();
        entry.touch();
        (entry.revision, entry.control.clone())
    }

    pub fn snapshot_with_control(
        &self, conversation_id: &str, control: ConversationControlState,
    ) -> ConversationSnapshot {
        self.snapshot_inner(conversation_id, Some(control))
    }

    /// Compare ID and original text while holding the same lock as remove,
    /// pop and steer. The turn guard releases the claim on any pre-commit exit.
    pub fn reserve_queued_turn(
        &self, conversation_id: &str, cancel: &Arc<AtomicBool>, item_id: &str, content: &str,
    ) -> bool {
        self.lock_convs().get_mut(conversation_id).is_some_and(|entry| {
            entry.owns_slot(cancel) && !cancel.load(Ordering::Acquire)
                && entry.queue.reserve_turn(item_id, content)
        })
    }

    pub fn commit_queued_turn(&self, conversation_id: &str, cancel: &Arc<AtomicBool>) {
        if let Some(entry) = self.lock_convs().get_mut(conversation_id) {
            if entry.owns_slot(cancel) && entry.queue.settle_turn(true) {
                entry.touch();
            }
        }
    }

    /// Separate-process runners must reserve before dispatch and settle on
    /// acceptance or rejection. An abandoned reservation never deletes a draft.
    pub fn queue_runner_admission(
        &self, conversation_id: &str, item_id: &str, submission_id: &str, action: &str, content: &str,
    ) -> Result<Vec<QueuedMessageItem>, &'static str> {
        let mut map = self.lock_convs();
        let entry = map.get_mut(conversation_id).ok_or("queued_message_stale")?;
        if action == "reserve" && entry.is_active() { return Err("queued_message_stale"); }
        entry.queue.runner_admission(item_id, submission_id, action, content)?;
        if action == "commit" { entry.touch(); }
        Ok(entry.queued_vec())
    }

    /// Enqueue a user message while a conversation is active (`"steer"` or `"queue"`).
    pub fn enqueue_message(
        &self, conversation_id: &str, content: String, mode: &str,
    ) -> Result<(QueuedMessageItem, Vec<QueuedMessageItem>, bool), &'static str> {
        self.enqueue_message_for_run(conversation_id, content, mode, None)
    }

    pub fn enqueue_message_for_run(
        &self, conversation_id: &str, content: String, mode: &str, expected_run_id: Option<&str>,
    ) -> Result<(QueuedMessageItem, Vec<QueuedMessageItem>, bool), &'static str> {
        let steer = mode.eq_ignore_ascii_case("steer");
        let (item, list, cancelled, run) = {
            let mut map = self.lock_convs();
            let entry = Self::entry_mut(&mut map, conversation_id);
            if steer && !entry.matches_queue_target(expected_run_id) { return Err("queued_message_stale"); }
            let item = entry.queue.enqueue(&content, steer)?;
            entry.touch();
            let cancelled = steer && entry.mark_cancel();
            (item, entry.queued_vec(), cancelled, entry.active_run_id.clone())
        };
        if let Some(id) = run.filter(|_| cancelled) {
            self.interactions.cancel_conversation_for_run(conversation_id, Some(&id), false);
        }
        Ok((item, list, cancelled))
    }

    /// Promote an existing queued message to the front and immediately cancel any active run.
    pub fn steer_queued_message_now(
        &self, conversation_id: &str, item_id: &str,
    ) -> Option<(QueuedMessageItem, Vec<QueuedMessageItem>, bool)> {
        self.steer_queued_message_for_run(conversation_id, item_id, None).ok()
    }

    pub fn steer_queued_message_for_run(
        &self, conversation_id: &str, item_id: &str, expected_run_id: Option<&str>,
    ) -> Result<(QueuedMessageItem, Vec<QueuedMessageItem>, bool), &'static str> {
        let (promoted, list, cancelled, run) = {
            let mut map = self.lock_convs();
            let missing = if expected_run_id.is_some() { "queued_message_stale" } else { "not_found" };
            let entry = map.get_mut(conversation_id).ok_or(missing)?;
            if !entry.matches_queue_target(expected_run_id) { return Err("queued_message_stale"); }
            let item = entry.queue.steer(item_id, missing)?;
            entry.touch();
            let cancelled = entry.mark_cancel();
            (item, entry.queued_vec(), cancelled, entry.active_run_id.clone())
        };
        if let Some(id) = run.filter(|_| cancelled) {
            self.interactions.cancel_conversation_for_run(conversation_id, Some(&id), false);
        }
        Ok((promoted, list, cancelled))
    }

    pub fn remove_queued_message(&self, conversation_id: &str, item_id: &str) -> (bool, Vec<QueuedMessageItem>) {
        self.mutate_queue(conversation_id, false, |entry| {
            let removed = entry.queue.remove(item_id);
            (removed, removed)
        })
    }

    pub fn pop_next_queued_message(
        &self, conversation_id: &str,
    ) -> (Option<QueuedMessageItem>, Vec<QueuedMessageItem>) {
        self.mutate_queue(conversation_id, None, |entry| {
            let next = entry.queue.pop();
            let changed = next.is_some();
            (next, changed)
        })
    }

    /// Capture the exact run before a durable queue write. A delayed steer
    /// must never cancel a successor that started during the commit.
    pub fn queue_target(&self, id: &str, expected: Option<&str>) -> Result<Option<String>, &'static str> {
        let map = self.lock_convs();
        match map.get(id) {
            Some(entry) if entry.matches_queue_target(expected) => Ok(entry.active_run_id.clone()),
            None if expected.is_none_or(str::is_empty) => Ok(None),
            _ => Err("queued_message_stale"),
        }
    }

    pub fn note_queue_change(&self, id: &str) {
        Self::entry_mut(&mut self.lock_convs(), id).touch();
    }

    pub fn queued_messages(&self, conversation_id: &str) -> Vec<QueuedMessageItem> {
        self.lock_convs().get(conversation_id).map(ConversationEntry::queued_vec).unwrap_or_default()
    }

    pub fn active_run_id(&self, conversation_id: &str) -> Option<String> {
        self.lock_convs().get(conversation_id)?.active_run_id.clone()
    }

    fn project_phase(entry: Option<&ConversationEntry>, pending: bool) -> ConversationPhase {
        match entry {
            Some(e) if e.phase == ConversationPhase::Running && pending => ConversationPhase::WaitingInteraction,
            Some(e) => e.phase,
            None if pending => ConversationPhase::WaitingInteraction,
            None => ConversationPhase::Idle,
        }
    }

    /// Identical phase projection to snapshot(), without copying the live turn or queued text.
    pub fn phase(&self, conversation_id: &str) -> ConversationPhase {
        let pending = self.interactions.with_pruned(|st, _| {
            st.queues.get(conversation_id).is_some_and(|q| !q.is_empty())
        });
        Self::project_phase(self.lock_convs().get(conversation_id), pending)
    }

    pub fn snapshot(&self, conversation_id: &str) -> ConversationSnapshot {
        self.snapshot_inner(conversation_id, None)
    }

    /// How far the live state is, without copying the text of the reply.
    pub fn live_position(&self, conversation_id: &str) -> LivePosition {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for pending in self.interactions.pending_for_conversation(conversation_id) {
            pending.request_id().hash(&mut hasher);
        }
        let map = self.lock_convs();
        let entry = map.get(conversation_id);
        entry.map(|e| (e.is_active(), &e.active_run_id, std::mem::discriminant(&e.phase))).hash(&mut hasher);
        LivePosition {
            state: hasher.finish(),
            revision: entry.map_or(0, |e| e.revision),
            bytes: entry.and_then(|e| e.live_turn.as_ref()).map_or(0, |turn| turn.text.len() + turn.reasoning.len()),
        }
    }

    fn snapshot_inner(
        &self, conversation_id: &str, override_control: Option<ConversationControlState>,
    ) -> ConversationSnapshot {
        let pending = self.interactions.pending_for_conversation(conversation_id);
        let map = self.lock_convs();
        let entry = map.get(conversation_id);
        let phase = Self::project_phase(entry, !pending.is_empty());
        let mut live_turn = entry.and_then(|e| e.live_turn.clone());
        if phase == ConversationPhase::WaitingInteraction {
            if let Some(ref mut turn) = live_turn {
                turn.record_stage(TurnActivityStage::WaitingForUser, now_ms(), false);
            }
        }
        ConversationSnapshot {
            schema_version: RUNTIME_SNAPSHOT_SCHEMA_VERSION,
            conversation_id: conversation_id.to_string(),
            revision: entry.map_or(0, |e| e.revision),
            phase,
            active_run_id: entry.and_then(|e| e.active_run_id.clone()),
            live_turn,
            handoff: None,
            pending_interactions: pending,
            control: override_control.unwrap_or_else(|| entry.map(|e| e.control.clone()).unwrap_or_default()),
            queued_messages: entry.map(ConversationEntry::queued_vec).unwrap_or_default(),
            background_tasks: Vec::new(),
            last_error: entry.and_then(|e| e.last_error.clone()),
            last_error_detail: entry.and_then(|e| e.last_error_detail.clone()),
            updated_at_ms: entry.map_or_else(now_ms, |e| e.updated_at_ms),
        }
    }
}
