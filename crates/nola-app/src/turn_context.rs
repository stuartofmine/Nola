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
use nola_types::{PermissionAction, PermissionProfile, PermissionRule, RuleScope};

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

/// Tool patterns governed by `SecurityPolicy.tool_policy.domain_policies.files`.
pub const FILES_DOMAIN_TOOL_PATTERNS: &[&str] = &[
    "write_file",
    "append_file",
    "edit_file",
    "multi_edit_file",
    "apply_patch",
    "delete_file",
    "move_file",
];

/// Tool patterns governed by `SecurityPolicy.tool_policy.domain_policies.shell`.
pub const SHELL_DOMAIN_TOOL_PATTERNS: &[&str] = &["bash", "bash_control", "pty_*", "code_exec"];

/// Tool patterns governed by `SecurityPolicy.tool_policy.domain_policies.network`.
pub const NETWORK_DOMAIN_TOOL_PATTERNS: &[&str] = &["web_fetch", "web_search"];

/// Tool patterns governed by `SecurityPolicy.tool_policy.domain_policies.mcp`.
pub const MCP_DOMAIN_TOOL_PATTERNS: &[&str] = &["mcp__*", "mcp_*"];

/// Tool patterns governed by `SecurityPolicy.tool_policy.domain_policies.browser_desktop`.
pub const BROWSER_DESKTOP_DOMAIN_TOOL_PATTERNS: &[&str] = &["browser", "computer"];

/// Enforce all `SecurityPolicy.tool_policy.domain_policies` (`files`, `shell`, `network`,
/// `mcp`, `browser_desktop`; `external_agents` is enforced by `ensure_external_agent_allowed`)
/// by injecting `RuleScope::CliOverride` `Deny` (for `"deny"`) or `Ask` (for explicit `"ask"`)
/// rules while respecting `"allow"` and unmodified default profile behavior.
pub fn apply_security_domain_policies(
    policy: &mut EffectivePolicy,
    turn_policy: &ResolvedTurnPolicy,
) {
    let domains = &turn_policy.security_policy.tool_policy.domain_policies;
    let explicit = &turn_policy.explicit_domains;

    let mut push_domain = |domain_key: &str,
                           decision: ToolDomainDecision,
                           patterns: &[&str],
                           default_is_allow: bool| {
        match decision {
            ToolDomainDecision::Deny => {
                for &tool_pat in patterns {
                    policy.rules.push(PermissionRule {
                        scope: RuleScope::CliOverride,
                        action: PermissionAction::Deny,
                        tool_pattern: tool_pat.into(),
                        resource_pattern: None,
                    });
                }
            }
            ToolDomainDecision::Ask if default_is_allow => {
                // Domains whose default is Allow (e.g. `network`: `web_fetch`/`web_search`)
                // explicitly switched to Ask should prompt before outbound access.
                for &tool_pat in patterns {
                    policy.rules.push(PermissionRule {
                        scope: RuleScope::CliOverride,
                        action: PermissionAction::Ask,
                        tool_pattern: tool_pat.into(),
                        resource_pattern: None,
                    });
                }
            }
            ToolDomainDecision::Ask if explicit.contains(domain_key) => {
                // Non-network domains set to Ask gate mutating calls AFTER read-only /
                // reversible-internal exemptions so read-only tools never spam approvals.
                for &tool_pat in patterns {
                    let pat = tool_pat.to_string();
                    if !policy.domain_ask_patterns.contains(&pat) {
                        policy.domain_ask_patterns.push(pat);
                    }
                }
            }
            ToolDomainDecision::Ask | ToolDomainDecision::Allow => {}
        }
    };

    push_domain("files", domains.files, FILES_DOMAIN_TOOL_PATTERNS, false);
    push_domain("shell", domains.shell, SHELL_DOMAIN_TOOL_PATTERNS, false);
    push_domain("network", domains.network, NETWORK_DOMAIN_TOOL_PATTERNS, true);
    push_domain("mcp", domains.mcp, MCP_DOMAIN_TOOL_PATTERNS, false);
    push_domain(
        "browser_desktop",
        domains.browser_desktop,
        BROWSER_DESKTOP_DOMAIN_TOOL_PATTERNS,
        false,
    );
}
