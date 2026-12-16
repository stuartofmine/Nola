// SPDX-License-Identifier: Apache-2.0
//! Unified per-turn policy resolution shared across all 4 turn execution pipelines:
//! Web/HTTP SSE (`web_server/chat_sse.rs`), CLI/Host (`cli/run_turn.rs`),
//! Core FFI/JNI agent turn (`core_agent_turn.rs`), and interactive TUI (`tui.rs`).
//!
//! Calling `resolve_turn_policy` guarantees that every turn:
//! 1. Loads `SecurityPolicySnapshot` and synchronizes the process-wide PII redaction override;
//! 2. Computes `network_allowed`, `external_agents_allowed`, `enable_local_dev_tools`,
//!    `auto_recall_memory`, and `effective_permission_profile` from ONE authoritative formula.

use std::collections::BTreeSet;

use nola_engine::EffectivePolicy;
use nola_store::Store;
use nola_types::PermissionProfile;

use crate::config::AppliedConfig;
use crate::security_policy::{
    load_explicit_domain_policies, load_security_policy, SecurityPolicySnapshot, ToolDomainDecision,
};

/// Canonical per-turn resolved policy derived from `SecurityPolicySnapshot`,
/// `AppliedConfig`, and per-conversation `runtime_state`.
#[derive(Debug, Clone)]
pub struct ResolvedTurnPolicy {
    pub security_policy: SecurityPolicySnapshot,
    pub explicit_domains: BTreeSet<String>,
    pub network_allowed: bool,
    pub external_agents_allowed: bool,
    pub enable_local_dev_tools: bool,
    pub auto_recall_memory: bool,
    pub effective_permission_profile: PermissionProfile,
}

/// Resolve the authoritative per-turn policy for any turn execution pipeline.
///
/// - Loads `security_policy::load_security_policy(store, cfg)` (which also syncs
///   `nola_llm::set_pii_redaction_mode_override`).
/// - Combines `cfg.network_policy != "deny"` AND
///   `security_policy.tool_policy.domain_policies.network != Deny`.
/// - Derives `external_agents_allowed` from
///   `security_policy.tool_policy.domain_policies.external_agents != Deny`.
/// - Derives `enable_local_dev_tools` from
///   `security_policy.tool_policy.enable_local_dev_tools`.
/// - Resolves `auto_recall_memory` from `explicit_auto_recall` (when supplied) or
///   `security_policy.data_boundary.auto_recall_memory_default`.
/// - Resolves `effective_permission_profile` consistently with `runtime_state` and
///   `security_policy.tool_policy.default_permission_profile`.
pub fn resolve_turn_policy(
    store: &Store,
    cfg: &AppliedConfig,
    conv_id: Option<&str>,
    explicit_auto_recall: Option<bool>,
    explicit_permission_override: Option<PermissionProfile>,
) -> ResolvedTurnPolicy {
    let security_policy = load_security_policy(store, cfg);
    let explicit_domains = load_explicit_domain_policies(store);

    let cfg_allows_network = !cfg
        .network_policy
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("deny"));
    let network_allowed = cfg_allows_network
        && security_policy.tool_policy.domain_policies.network != ToolDomainDecision::Deny;

    let external_agents_allowed =
        security_policy.tool_policy.domain_policies.external_agents != ToolDomainDecision::Deny;

    let enable_local_dev_tools = security_policy.tool_policy.enable_local_dev_tools;

    let auto_recall_memory =
        explicit_auto_recall.unwrap_or(security_policy.data_boundary.auto_recall_memory_default);

    let default_profile = PermissionProfile::parse_strict(
        &security_policy.tool_policy.default_permission_profile,
    )
    .unwrap_or(PermissionProfile::WorkspaceAuto);

    let effective_permission_profile = match (explicit_permission_override, conv_id) {
        (Some(explicit), Some(id)) => {
            crate::runtime_state::override_permission_profile_for_turn(store, id, explicit)
                .unwrap_or(explicit)
        }
        (Some(explicit), None) => explicit,
        (None, Some(id)) => {
            crate::runtime_state::permission_profile_for_turn(store, id, default_profile)
                .unwrap_or(default_profile)
        }
        (None, None) => default_profile,
    };

    ResolvedTurnPolicy {
        security_policy,
        explicit_domains,
        network_allowed,
        external_agents_allowed,
        enable_local_dev_tools,
        auto_recall_memory,
        effective_permission_profile,
    }
}

/// Gate external agent execution against the resolved security policy.
pub fn ensure_external_agent_allowed(policy: &ResolvedTurnPolicy) -> Result<(), String> {
    if policy.external_agents_allowed {
        Ok(())
    } else {
        Err(
            "external_agents_denied: External agent execution is disabled by security policy."
                .into(),
        )
    }
}

pub use nola_modules::tool_policy::apply_local_dev_tools_policy;

pub fn apply_security_domain_policies(policy: &mut EffectivePolicy, turn: &ResolvedTurnPolicy) {
    turn.security_policy.tool_policy.domain_policies.apply(policy, &turn.explicit_domains);
}

/// Resolve explicit expert references against the local directory. A selected ID
/// takes precedence over a display name, which need not be unique.
pub(crate) fn expert_blocks<'a>(
    store: &Store,
    selections: impl Iterator<Item = &'a serde_json::Value>,
    prompt: &str,
    include_directory: bool,
) -> Result<Vec<nola_types::FrozenSystemBlock>, String> {
    use crate::json_args::JsonValueExt;
    use nola_engine::subagents::is_callable_expert_record;
    use nola_types::FrozenSystemBlock;
    use serde_json::Value;

    let mut ids = BTreeSet::new();
    let mut names: BTreeSet<_> = nola_modules::parse_expert_mentions(prompt)
        .into_iter().map(|name| name.to_lowercase()).collect();
    for sel in selections {
        if let Some(id) = sel.as_str().or_else(|| sel.str_non_empty(&["agent_id", "agentId", "expert_id", "id"])) {
            ids.insert(id.trim());
        } else if let Some(name) = sel.str_non_empty(&["name", "display_name", "label"]) {
            names.insert(name.trim_start_matches('@').to_lowercase());
        }
    }
    let records = if include_directory || !names.is_empty() {
        store.list_module_records::<Value>("expert_peer").map_err(|e| e.to_string())?
    } else {
        let mut records = Vec::new();
        for id in &ids {
            if let Some(v) = store.get_module_record::<Value>("expert_peer", id).map_err(|e| e.to_string())? {
                records.push(v);
            }
        }
        records
    };
    let mut directory = Vec::new();
    let mut active = Vec::new();
    for rec in records.iter().filter(|v| is_callable_expert_record(v)) {
        let Some(name) = rec.str_non_empty(&["name"]) else { continue };
        let Some(id) = rec.str_non_empty(&["id"]) else { continue };
        let role = rec.str_or(&["role"], "specialist");
        let desc = rec.str_or(&["description"], "").trim();
        let entry = format!("@{name} (id={id}, role={role}) {desc}");
        if include_directory && directory.len() < 32 {
            let tools = rec.arr_any(&["allowed_tools"]).map(Vec::as_slice).unwrap_or_default();
            let line = format!("- {entry} tools={}", serde_json::json!(tools));
            directory.push(line.chars().take(512).collect::<String>());
        }
        if ids.contains(id) || names.contains(&name.to_lowercase()) {
            let persona = rec.str_non_empty(&["system_prompt"])
                .or_else(|| rec.pointer("/defaults/systemPrompt").and_then(Value::as_str))
                .unwrap_or("").trim();
            active.push(format!("### {entry}\n{persona}"));
        }
    }
    let mut blocks = Vec::new();
    if !directory.is_empty() {
        blocks.push(FrozenSystemBlock {
            id: "saved_experts_directory".into(),
            text: format!("Saved Nola experts (delegate_expert when available):\n{}", directory.join("\n")),
        });
    }
    if !active.is_empty() {
        blocks.push(FrozenSystemBlock {
            id: "active_expert_mentions".into(),
            text: format!("Use these selected expert personas. Delegate only when helpful and permitted:\n{}", active.join("\n")),
        });
    }
    Ok(blocks)
}

pub(crate) fn delegation_block(selection: serde_json::Value) -> nola_types::FrozenSystemBlock {
    nola_types::FrozenSystemBlock {
        id: "active_expert_mentions".into(),
        text: format!("Selected experts: {selection}. Delegate the requested work to each via delegate_expert using the ID as expert_name. Answer using their results. Report any unavailable expert or failed delegation."),
    }
}
