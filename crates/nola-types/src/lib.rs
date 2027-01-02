// SPDX-License-Identifier: AGPL-3.0-only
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
pub mod changes;
pub mod commands;
pub mod conversation_access;
pub mod data_tier;
pub mod error;
pub mod external_agents;
pub mod identity_color;
pub mod locale;
pub mod markdown;
pub mod reveal;
pub mod media;
pub mod memory;
pub mod model;
pub mod modules;
pub mod net;
pub mod policy;
pub mod presentation;
pub mod tex;
pub mod tool;

pub use budget::*;
pub use changes::ChangeTopic;
pub use data_tier::DataTrustTier;
pub use error::{CanonicalError, ErrorCategory, RecoveryAction};
pub use external_agents::{
    canonical_execution_backend_id, display_execution_backend_name, extract_semver,
    is_supported_external_agent, semver_at_least, ExternalAgentId, ExternalAgentSpec,
    InstallCommandSpec, SUPPORTED_EXTERNAL_AGENTS,
};
pub use model::*;
pub use modules::*;
pub use policy::*;
pub use presentation::{
    classify_tool_execution_stage, context_size, strip_markdown_preview, summarize_completed_stages, token_count,
    CompletedStageCount,
};
pub use tool::*;

use std::sync::atomic::{AtomicI64, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::Value;

static LAST_NOW_MS: AtomicI64 = AtomicI64::new(0);

/// The folder that holds `.nola`.
pub fn default_home_dir() -> std::path::PathBuf {
    ["NOLA_HOME", "HOME", "USERPROFILE"]
        .iter()
        .find_map(|k| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()))
        .map_or_else(|| std::path::PathBuf::from("."), std::path::PathBuf::from)
}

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

/// Native clients spell the same UUID using different ASCII case. Other
/// conversation identifiers are opaque, including user-defined CLI ids.
pub fn is_session_uuid(id: &str) -> bool {
    id.len() == 36 && uuid::Uuid::try_parse(id).is_ok()
}

/// Generated question attachment IDs share this shape. Actual ownership
/// comes from a scoped record and the question's reference, never the prefix.
pub fn is_question_resource_id(id: &str) -> bool {
    id.strip_prefix("doc-").is_some_and(is_session_uuid)
}

pub fn same_session_id(left: &str, right: &str) -> bool {
    left == right || (is_session_uuid(left) && left.eq_ignore_ascii_case(right))
}

/// Transcript rows are immutable. Replacing a question creates a new row.
pub const STORED_MESSAGE_REVISION: i64 = 1;

pub fn session_revision(meta: &Value) -> i64 {
    meta["revision"].as_i64().unwrap_or(1).max(1)
}

/// Generate a new UUIDv4 string.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
