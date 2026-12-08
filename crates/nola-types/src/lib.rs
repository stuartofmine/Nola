// SPDX-License-Identifier: Apache-2.0
//! Single Source of Truth domain types for Nola v2.
//!
//! Architectural invariants enforced at compile time:
//! 1. `ToolModelPayload` makes silent text-vs-data drops unrepresentable.
//! 2. `VersionTransition` makes missing `before_version`/`after_version` on file
//!    mutations unrepresentable.
//! 3. `StructuredModelRequest` separates immutable system prefix, prefix-stable
//!    tools, history (strictly User/Assistant/Tool), and ephemeral tail reminders,
//!    making mid-conversation `role: "system"` KV-cache wipes unrepresentable.
//! 4. One unified UTF-8/CJK `TokenEstimator` and `ContextBudget` across the workspace.

pub mod budget;
pub mod conversation_access;
pub mod error;
pub mod external_agents;
pub mod model;
pub mod modules;
pub mod policy;
pub mod tool;

pub use budget::*;
pub use error::{CanonicalError, ErrorCategory, RecoveryAction};
pub use external_agents::{
    canonical_execution_backend_id, display_execution_backend_name, extract_semver,
    is_supported_external_agent, semver_at_least, ExternalAgentId, ExternalAgentSpec,
    InstallCommandSpec, SUPPORTED_EXTERNAL_AGENTS,
};
pub use model::*;
pub use modules::*;
pub use policy::*;
pub use tool::*;

use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

static LAST_NOW_MS: AtomicI64 = AtomicI64::new(0);

/// Stable SHA-256 hex helper shared across crates.
pub fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(bytes))
}

/// Authoritative classification of who produced an assistant reply so all 5
/// client platforms distinguish normal Nola replies, Expert replies, External
/// Agent replies (Codex, Antigravity, Claude Code, OpenCode), and combined
/// Expert-via-External replies without client-side heuristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReplyAttributionKind {
    #[default]
    Nola,
    Expert,
    ExternalAgent,
    ExpertViaExternal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct ReplyAttribution {
    pub kind: ReplyAttributionKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expert_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expert_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
}

impl ReplyAttribution {
    /// Canonical human-readable display name for an execution backend ID.
    pub fn display_backend_name(backend_id: &str) -> String {
        display_execution_backend_name(backend_id)
    }

    /// Build a canonical `ReplyAttribution` from optional expert, execution backend, and model metadata.
    pub fn resolve(
        expert_id: Option<&str>,
        expert_name: Option<&str>,
        backend_id: Option<&str>,
        model_id: Option<&str>,
    ) -> Self {
        let exp_id = expert_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let exp_name = expert_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let raw_backend = backend_id
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("nola"));
        let b_id = raw_backend.map(|s| {
            ExternalAgentId::parse(s)
                .map(|id| id.as_str().to_string())
                .unwrap_or_else(|| s.to_ascii_lowercase())
        });
        let b_name = raw_backend.map(Self::display_backend_name);
        let m_id = model_id
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let has_expert = exp_id.is_some() || exp_name.is_some();
        let has_external = b_id.is_some();
        let kind = match (has_expert, has_external) {
            (true, true) => ReplyAttributionKind::ExpertViaExternal,
            (true, false) => ReplyAttributionKind::Expert,
            (false, true) => ReplyAttributionKind::ExternalAgent,
            (false, false) => ReplyAttributionKind::Nola,
        };
        Self {
            kind,
            expert_id: exp_id,
            expert_name: exp_name,
            backend_id: b_id,
            backend_name: b_name,
            model_id: m_id,
        }
    }
}

/// Core session metadata persisted in `nola-store`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub workspace_root: String,
    pub model_connection: Option<String>,
    pub model_id: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Canonical append-only event record stored per session/scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionEvent {
    pub scope: String,
    pub seq: i64,
    pub kind: String,
    pub payload: Value,
    pub created_at_ms: i64,
}

/// Current epoch milliseconds with a process-global monotonic lower bound
/// so timestamps never move backward across wall-clock adjustments.
pub fn now_ms() -> i64 {
    let wall = chrono::Utc::now().timestamp_millis();
    let mut prev = LAST_NOW_MS.load(Ordering::Relaxed);
    loop {
        let next = wall.max(prev);
        match LAST_NOW_MS.compare_exchange_weak(prev, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => return next,
            Err(actual) => prev = actual,
        }
    }
}

/// Generate a new UUIDv4 string.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_ms_is_monotonic_even_if_wall_clock_moves_backward() {
        let first = now_ms();
        let future = first.saturating_add(60_000);
        LAST_NOW_MS.fetch_max(future, Ordering::Relaxed);
        let second = now_ms();
        assert!(second >= future);
        let third = now_ms();
        assert!(third >= second);
    }

    #[test]
    fn reply_attribution_resolves_all_four_kinds_and_backend_names() {
        let nola = ReplyAttribution::resolve(None, None, Some("nola"), Some("gpt-6.2-sol"));
        assert_eq!(nola.kind, ReplyAttributionKind::Nola);
        assert_eq!(nola.backend_id, None);

        let expert = ReplyAttribution::resolve(Some("exp-1"), Some("Architect"), None, Some("gpt-6.2-sol"));
        assert_eq!(expert.kind, ReplyAttributionKind::Expert);
        assert_eq!(expert.expert_name.as_deref(), Some("Architect"));

        let ext = ReplyAttribution::resolve(None, None, Some("antigravity"), Some("gemini-4-neon"));
        assert_eq!(ext.kind, ReplyAttributionKind::ExternalAgent);
        assert_eq!(ext.backend_name.as_deref(), Some("Antigravity"));

        let both = ReplyAttribution::resolve(Some("exp-1"), Some("Architect"), Some("codex"), Some("gpt-6.2-sol"));
        assert_eq!(both.kind, ReplyAttributionKind::ExpertViaExternal);
        assert_eq!(both.expert_name.as_deref(), Some("Architect"));
        assert_eq!(both.backend_name.as_deref(), Some("Codex"));
    }
}
