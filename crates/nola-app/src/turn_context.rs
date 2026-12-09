// SPDX-License-Identifier: Apache-2.0
//! Unified per-turn policy resolution shared across all 4 turn execution pipelines:
//! Web/HTTP SSE (`web_server/chat_sse.rs`), CLI/Host (`cli/run_turn.rs`),
//! Core FFI/JNI agent turn (`core_agent_turn.rs`), and interactive TUI (`tui.rs`).
//!
//! Calling `resolve_turn_policy` guarantees that every turn:
//! 1. Loads `SecurityPolicySnapshot` and synchronizes the process-wide PII redaction override;
//! 2. Computes `network_allowed`, `external_agents_allowed`, `enable_local_dev_tools`,
//!    `auto_recall_memory`, and `effective_permission_profile` from ONE authoritative formula.

use nola_engine::EffectivePolicy;
use nola_store::Store;
use nola_types::{PermissionAction, PermissionProfile, PermissionRule, RuleScope};

use crate::config::AppliedConfig;
use crate::security_policy::{load_security_policy, SecurityPolicySnapshot, ToolDomainDecision};

/// Canonical per-turn resolved policy derived from `SecurityPolicySnapshot`,
/// `AppliedConfig`, and per-conversation `runtime_state`.
#[derive(Debug, Clone)]
pub struct ResolvedTurnPolicy {
    pub security_policy: SecurityPolicySnapshot,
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

/// Tool patterns denied when `enable_local_dev_tools` is disabled in security policy.
pub const LOCAL_DEV_TOOL_PATTERNS: &[&str] = &[
    "bash",
    "bash_control",
    "pty_exec",
    "code_exec",
    "write_file",
    "append_file",
    "edit_file",
    "apply_patch",
    "delete_file",
    "multi_edit_file",
    "move_file",
    "set_workspace",
    "git",
    "notebook",
    "workspace_checkpoint",
    "lsp",
];

/// Apply the `enable_local_dev_tools` deny rules onto an `EffectivePolicy`.
pub fn apply_local_dev_tools_policy(policy: &mut EffectivePolicy, enable_local_dev_tools: bool) {
    if !enable_local_dev_tools {
        for &tool_pat in LOCAL_DEV_TOOL_PATTERNS {
            policy.rules.push(PermissionRule {
                scope: RuleScope::CliOverride,
                action: PermissionAction::Deny,
                tool_pattern: tool_pat.into(),
                resource_pattern: None,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::load_active_config;
    use crate::security_policy::patch_security_policy;
    use nola_llm::{
        pii_redaction_mode_override, set_pii_redaction_mode_override, PiiRedactionModeOverride,
    };
    use serde_json::json;

    #[test]
    fn resolve_turn_policy_syncs_pii_and_enforces_network_and_external_agents() {
        let store = Store::open_in_memory().unwrap();
        set_pii_redaction_mode_override(PiiRedactionModeOverride::Auto);

        patch_security_policy(
            &store,
            &json!({
                "data_boundary": {
                    "pii_redaction_mode": "always",
                    "auto_recall_memory_default": false
                },
                "tool_policy": {
                    "enable_local_dev_tools": false,
                    "domain_policies": {
                        "network": "deny",
                        "external_agents": "deny"
                    }
                }
            }),
        )
        .unwrap();

        let cfg = load_active_config(&store);
        let resolved = resolve_turn_policy(&store, &cfg, Some("conv-sec-1"), None, None);

        assert_eq!(pii_redaction_mode_override(), PiiRedactionModeOverride::Always);
        assert!(!resolved.network_allowed);
        assert!(!resolved.external_agents_allowed);
        assert!(!resolved.enable_local_dev_tools);
        assert!(!resolved.auto_recall_memory);

        let err = ensure_external_agent_allowed(&resolved).unwrap_err();
        assert!(
            err.starts_with("external_agents_denied:"),
            "unexpected error: {err}"
        );

        // Reset global atomic so sibling tests see the default state.
        set_pii_redaction_mode_override(PiiRedactionModeOverride::Auto);
    }

    #[test]
    fn resolve_turn_policy_denies_network_when_cfg_network_policy_is_deny() {
        let store = Store::open_in_memory().unwrap();
        let mut cfg = load_active_config(&store);
        cfg.network_policy = Some("deny".to_string());

        let resolved = resolve_turn_policy(&store, &cfg, None, None, None);
        assert!(!resolved.network_allowed);
        assert!(resolved.external_agents_allowed);
        assert!(ensure_external_agent_allowed(&resolved).is_ok());

        cfg.network_policy = Some("allow".to_string());
        let allowed = resolve_turn_policy(&store, &cfg, None, None, None);
        assert!(allowed.network_allowed);
    }

    #[test]
    fn resolve_turn_policy_auto_recall_override_takes_precedence() {
        let store = Store::open_in_memory().unwrap();
        patch_security_policy(
            &store,
            &json!({
                "data_boundary": {
                    "auto_recall_memory_default": false
                }
            }),
        )
        .unwrap();
        let cfg = load_active_config(&store);

        let default_resolved = resolve_turn_policy(&store, &cfg, None, None, None);
        assert!(!default_resolved.auto_recall_memory);

        let forced_on = resolve_turn_policy(&store, &cfg, None, Some(true), None);
        assert!(forced_on.auto_recall_memory);

        patch_security_policy(
            &store,
            &json!({
                "data_boundary": {
                    "auto_recall_memory_default": true
                }
            }),
        )
        .unwrap();

        let default_on = resolve_turn_policy(&store, &cfg, None, None, None);
        assert!(default_on.auto_recall_memory);

        let forced_off = resolve_turn_policy(&store, &cfg, None, Some(false), None);
        assert!(!forced_off.auto_recall_memory);
    }

    #[test]
    fn resolve_turn_policy_permission_profile_consistent_with_runtime_state() {
        let store = Store::open_in_memory().unwrap();
        patch_security_policy(
            &store,
            &json!({
                "tool_policy": {
                    "default_permission_profile": "cautious"
                }
            }),
        )
        .unwrap();
        let cfg = load_active_config(&store);

        // 1. Fresh conversation inherits security policy default ("cautious") and persists it.
        let r1 = resolve_turn_policy(&store, &cfg, Some("conv-perm-1"), None, None);
        assert_eq!(r1.effective_permission_profile, PermissionProfile::Cautious);
        let control = crate::runtime_state::load_conversation_control_state(&store, "conv-perm-1");
        assert_eq!(control.permission_profile, "cautious");

        // 2. Explicit override updates runtime_state and wins on that turn & subsequent turns.
        let r2 = resolve_turn_policy(
            &store,
            &cfg,
            Some("conv-perm-1"),
            None,
            Some(PermissionProfile::AllowAll),
        );
        assert_eq!(r2.effective_permission_profile, PermissionProfile::AllowAll);
        let control_after =
            crate::runtime_state::load_conversation_control_state(&store, "conv-perm-1");
        assert_eq!(control_after.permission_profile, "allow_all");

        // 3. Subsequent turn without explicit override reads persisted "allow_all" from runtime_state.
        let r3 = resolve_turn_policy(&store, &cfg, Some("conv-perm-1"), None, None);
        assert_eq!(r3.effective_permission_profile, PermissionProfile::AllowAll);
    }
}
