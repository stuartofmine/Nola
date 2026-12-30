// SPDX-License-Identifier: AGPL-3.0-only
//! What the person allows each type of tool to do, for every run, whoever starts it.
use crate::EffectivePolicy;
use nola_store::{Store, StoreError};
use nola_types::{PermissionAction, PermissionRule, RuleScope};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub use nola_store::data_tier::KV_SECURITY_POLICY;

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

/// What the person set for each type of tool. `Allow` adds nothing: the permission mode decides.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolDomainPolicies {
    pub files: ToolDomainDecision,
    pub shell: ToolDomainDecision,
    pub network: ToolDomainDecision,
    pub mcp: ToolDomainDecision,
    pub browser_desktop: ToolDomainDecision,
    pub external_agents: ToolDomainDecision,
}

impl Default for ToolDomainPolicies {
    fn default() -> Self {
        use ToolDomainDecision::Allow;
        Self { files: Allow, shell: Allow, network: Allow, mcp: Allow, browser_desktop: Allow, external_agents: Allow }
    }
}

/// The saved choices as they take effect. Earlier versions saved "ask" for types nobody had
/// chosen and listed the chosen ones beside them; an "ask" that was not chosen never applied.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedToolDomains {
    pub domain_policies: ToolDomainPolicies,
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub explicit_domains: BTreeSet<String>,
}

impl SavedToolDomains {
    pub fn in_effect(&self) -> ToolDomainPolicies {
        use ToolDomainDecision::{Allow, Ask};
        let mut domains = self.domain_policies.clone();
        for (name, decision) in [
            ("files", &mut domains.files),
            ("shell", &mut domains.shell),
            ("mcp", &mut domains.mcp),
            ("browser_desktop", &mut domains.browser_desktop),
        ] {
            if *decision == Ask && !self.explicit_domains.contains(name) {
                *decision = Allow;
            }
        }
        // An external agent asks through its own permission mode, so there is no "ask" here.
        if domains.external_agents == Ask {
            domains.external_agents = Allow;
        }
        domains
    }
}

/// Off together with the switch for development tools.
const LOCAL_DEV_TOOL_PATTERNS: &[&str] = &[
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
            "notebook",
            "workspace_checkpoint",
            "merge_or_discard_work",
        ],
        "shell" => &["bash", "bash_control", "pty_*", "code_exec"],
        "network" => &["web_fetch", "web_search", "generate_image", "generate_video"],
        "mcp" => &["mcp__*", "mcp_*"],
        "browser_desktop" => &["browser", "computer"],
        _ => &[],
    }
}

impl EffectivePolicy {
    /// Deny and ask win over every rule and grant that this policy already has or gets later.
    /// Saying it twice changes nothing.
    pub fn apply_saved_limits(&mut self, store: &Store) {
        use ToolDomainDecision::*;
        let ToolLimits { domains, dev_tools } = ToolLimits::saved(store);
        if !dev_tools { self.limit(LOCAL_DEV_TOOL_PATTERNS, PermissionAction::Deny); }
        self.network_allowed &= domains.network != Deny;
        for (domain, decision) in [
            ("files", domains.files),
            ("shell", domains.shell),
            ("network", domains.network),
            ("mcp", domains.mcp),
            ("browser_desktop", domains.browser_desktop),
        ] {
            match decision {
                Deny => self.limit(patterns(domain), PermissionAction::Deny),
                // Not a rule: a grant given to one automation still wins over it.
                Ask => for &pattern in patterns(domain) {
                    if !self.domain_ask_patterns.iter().any(|p| p == pattern) { self.domain_ask_patterns.push(pattern.into()); }
                },
                Allow => {}
            }
        }
    }

    /// Lets a run use the types of tools that the person approved for it beforehand.
    /// Not at the scope of the person's own rules, which a run reads again and again.
    pub fn grant_tool_types(&mut self, types: &[String]) {
        for domain in types { self.limit(patterns(domain), PermissionAction::Allow); }
    }

    fn limit(&mut self, patterns: &[&str], action: PermissionAction) {
        for &pattern in patterns {
            let rule = PermissionRule { scope: RuleScope::CliOverride, action, tool_pattern: pattern.into(), resource_pattern: None };
            if !self.rules.contains(&rule) { self.add_rule(rule); }
        }
    }
}

/// The saved limits, for work that is not a run of a model.
pub struct ToolLimits {
    pub domains: ToolDomainPolicies,
    pub dev_tools: bool,
}

impl ToolLimits {
    /// Nothing is allowed while the settings cannot be read.
    pub fn saved(store: &Store) -> Self {
        use ToolDomainDecision::Deny;
        Self::read(store).unwrap_or(Self {
            domains: ToolDomainPolicies { files: Deny, shell: Deny, network: Deny, mcp: Deny, browser_desktop: Deny, external_agents: Deny },
            dev_tools: false,
        })
    }

    fn read(store: &Store) -> Result<Self, StoreError> {
        let domains = match store.get_kv(KV_SECURITY_POLICY)? {
            Some(saved) => serde_json::from_value::<SavedToolDomains>(saved)?.in_effect(),
            None => Default::default(),
        };
        let dev_tools = store.get_kv("agent_settings")?.and_then(|v| v["enable_local_dev_tools"].as_bool()).unwrap_or(true);
        Ok(Self { domains, dev_tools })
    }

    pub fn script_allowed(&self, granted: &[String]) -> bool {
        self.dev_tools && self.domains.shell != ToolDomainDecision::Deny && granted.iter().any(|c| c == "shell")
    }
}
