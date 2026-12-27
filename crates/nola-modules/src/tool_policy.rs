// SPDX-License-Identifier: AGPL-3.0-only
//! Shared tool domain enforcement for interactive turns and unattended jobs.
use nola_engine::EffectivePolicy;
use nola_store::Store;
use nola_types::{PermissionAction, PermissionRule, RuleScope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const KV_SECURITY_POLICY: &str = "security_policy_v1";
pub const KV_APPLIED_CONFIG: &str = "nola_v2_applied_config";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolDomainDecision {
    Allow,
    Ask,
    Deny,
}

impl ToolDomainDecision {
    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "allow" => Ok(Self::Allow),
            "ask" => Ok(Self::Ask),
            "deny" => Ok(Self::Deny),
            other => Err(format!("invalid tool domain decision '{other}': expected allow, ask, or deny")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDomainPolicies {
    #[serde(default = "default_ask")]
    pub files: ToolDomainDecision,
    #[serde(default = "default_ask")]
    pub shell: ToolDomainDecision,
    #[serde(default = "default_allow")]
    pub network: ToolDomainDecision,
    #[serde(default = "default_ask")]
    pub mcp: ToolDomainDecision,
    #[serde(default = "default_ask")]
    pub browser_desktop: ToolDomainDecision,
    #[serde(default = "default_allow")]
    pub external_agents: ToolDomainDecision,
}

fn default_ask() -> ToolDomainDecision {
    ToolDomainDecision::Ask
}

fn default_allow() -> ToolDomainDecision {
    ToolDomainDecision::Allow
}

impl Default for ToolDomainPolicies {
    fn default() -> Self {
        Self {
            files: ToolDomainDecision::Ask,
            shell: ToolDomainDecision::Ask,
            network: ToolDomainDecision::Allow,
            mcp: ToolDomainDecision::Ask,
            browser_desktop: ToolDomainDecision::Ask,
            external_agents: ToolDomainDecision::Allow,
        }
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

fn patterns(domain: &str) -> &'static [&'static str] {
    match domain {
        "files" => &[
            "write_file",
            "append_file",
            "edit_file",
            "multi_edit_file",
            "apply_patch",
            "delete_file",
            "move_file",
        ],
        "shell" => &["bash", "bash_control", "pty_*", "code_exec"],
        "network" => &["web_fetch", "web_search"],
        "mcp" => &["mcp__*", "mcp_*"],
        "browser_desktop" => &["browser", "computer"],
        _ => &[],
    }
}

fn add_rules(policy: &mut EffectivePolicy, domain: &str, scope: RuleScope, action: PermissionAction) {
    for &pattern in patterns(domain) {
        let rule = PermissionRule { scope, action, tool_pattern: pattern.into(), resource_pattern: None };
        if !policy.rules.contains(&rule) {
            policy.add_rule(rule);
        }
    }
}

impl ToolDomainPolicies {
    pub fn script_allowed(&self, local: bool, active: &[String]) -> bool {
        local && self.shell != ToolDomainDecision::Deny && active.iter().any(|c| c == "shell")
    }

    pub fn apply(&self, policy: &mut EffectivePolicy, explicit: &BTreeSet<String>) {
        use ToolDomainDecision::*;
        for (domain, decision) in [
            ("files", self.files),
            ("shell", self.shell),
            ("network", self.network),
            ("mcp", self.mcp),
            ("browser_desktop", self.browser_desktop),
        ] {
            match decision {
                Deny => add_rules(policy, domain, RuleScope::CliOverride, PermissionAction::Deny),
                // Route explicit Ask (including network) through domain_ask_patterns so explicit
                // per-automation CliOverride Allow grants are honored consistently across all domains.
                Ask if domain == "network" || explicit.contains(domain) => {
                    for &pattern in patterns(domain) {
                        if !policy.domain_ask_patterns.iter().any(|p| p == pattern) {
                            policy.domain_ask_patterns.push(pattern.into());
                        }
                    }
                }
                Ask | Allow => {}
            }
        }
    }
}

pub fn apply_grants(policy: &mut EffectivePolicy, active: &[String]) {
    // Use CliOverride (not User) so AgentEngine's middleware.rs (`effective_policy_snapshot`),
    // which strips RuleScope::User rules before reloading chat-session grants, does not wipe
    // scheduled automation grants. At CliOverride scope, Deny/Ask still strictly beat Allow.
    for domain in active {
        add_rules(policy, domain, RuleScope::CliOverride, PermissionAction::Allow);
    }
}

// Read restrictions at execution time, even in a worker without an interactive host.
pub(crate) fn apply_scheduled(
    store: &Store,
    policy: &mut EffectivePolicy,
    active: &[String],
) -> Result<bool, String> {
    #[derive(Default, Deserialize)]
    #[serde(default)]
    struct Restrictions {
        domain_policies: ToolDomainPolicies,
        explicit_domains: BTreeSet<String>,
    }
    let read = |key| store.get_kv(key).map_err(|e| e.to_string());
    let restrictions: Restrictions = read(KV_SECURITY_POLICY)?
        .map(serde_json::from_value)
        .transpose()
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let domains = restrictions.domain_policies;
    let local = read("agent_settings")?.and_then(|v| v["enable_local_dev_tools"].as_bool()).unwrap_or(true);
    let network_denied = read(KV_APPLIED_CONFIG)?
        .is_some_and(|v| v["network_policy"].as_str().is_some_and(|s| s.trim().eq_ignore_ascii_case("deny")));
    policy.network_allowed &= !network_denied
        && domains.network != ToolDomainDecision::Deny
        && active.iter().any(|c| c == "network");
    apply_grants(policy, active);
    apply_local_dev_tools_policy(policy, local);
    domains.apply(policy, &restrictions.explicit_domains);
    Ok(domains.script_allowed(local, active))
}
