// SPDX-License-Identifier: Apache-2.0
//! Single source of truth for supported external execution-agent backends across
//! Rust Core, CLI/TUI, Web/Windows, macOS, iOS, and Android.

use serde::{Deserialize, Serialize};

/// Canonical identifier for a supported external CLI execution agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalAgentId {
    Codex,
    ClaudeCode,
    Antigravity,
    OpenCode,
}

/// Static metadata describing a supported external CLI execution agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalAgentSpec {
    pub id: ExternalAgentId,
    pub canonical_id: &'static str,
    pub display_name: &'static str,
    pub binary_name: &'static str,
    pub binary_env_override: Option<&'static str>,
    pub aliases: &'static [&'static str],
    pub supports_permission_bridge: bool,
    pub supports_cancel: bool,
    pub supports_resume: bool,
}

/// Authoritative ordered list of all supported external execution agents.
/// Adding or removing a supported external agent here automatically propagates
/// through Core discovery, usage probing, turn routing, orchestrator validation,
/// expert executors, and all 5 client platforms.
pub const SUPPORTED_EXTERNAL_AGENTS: &[ExternalAgentSpec] = &[
    ExternalAgentSpec {
        id: ExternalAgentId::Codex,
        canonical_id: "codex",
        display_name: "Codex",
        binary_name: "codex",
        binary_env_override: None,
        aliases: &["codex"],
        supports_permission_bridge: true,
        supports_cancel: true,
        supports_resume: true,
    },
    ExternalAgentSpec {
        id: ExternalAgentId::ClaudeCode,
        canonical_id: "claude_code",
        display_name: "Claude Code",
        binary_name: "claude",
        binary_env_override: None,
        aliases: &["claude_code", "claude-code", "claude"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
    },
    ExternalAgentSpec {
        id: ExternalAgentId::Antigravity,
        canonical_id: "antigravity",
        display_name: "Antigravity",
        binary_name: "agy",
        binary_env_override: Some("NOLA_AGY_BIN"),
        aliases: &["antigravity", "agy"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
    },
    ExternalAgentSpec {
        id: ExternalAgentId::OpenCode,
        canonical_id: "opencode",
        display_name: "OpenCode",
        binary_name: "opencode",
        binary_env_override: None,
        aliases: &["opencode", "open_code", "open-code"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
    },
];

impl ExternalAgentId {
    /// Parse a raw backend ID or known alias into its canonical `ExternalAgentId`.
    pub fn parse(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_lowercase();
        if normalized.is_empty() {
            return None;
        }
        SUPPORTED_EXTERNAL_AGENTS
            .iter()
            .find(|spec| {
                spec.canonical_id == normalized
                    || spec.aliases.iter().any(|alias| *alias == normalized)
            })
            .map(|spec| spec.id)
    }

    /// Return the static specification for this external agent.
    pub const fn spec(self) -> &'static ExternalAgentSpec {
        match self {
            Self::Codex => &SUPPORTED_EXTERNAL_AGENTS[0],
            Self::ClaudeCode => &SUPPORTED_EXTERNAL_AGENTS[1],
            Self::Antigravity => &SUPPORTED_EXTERNAL_AGENTS[2],
            Self::OpenCode => &SUPPORTED_EXTERNAL_AGENTS[3],
        }
    }

    /// Return the canonical wire ID (e.g. `"codex"`, `"claude_code"`, `"antigravity"`, `"opencode"`).
    pub const fn as_str(self) -> &'static str {
        self.spec().canonical_id
    }

    /// Return the canonical human-readable display name.
    pub const fn display_name(self) -> &'static str {
        self.spec().display_name
    }

    /// Return all supported external agent specifications in canonical order.
    pub const fn all() -> &'static [ExternalAgentSpec] {
        SUPPORTED_EXTERNAL_AGENTS
    }
}

/// Returns true if `backend` resolves to one of Core's supported external agents.
pub fn is_supported_external_agent(backend: Option<&str>) -> bool {
    backend.and_then(ExternalAgentId::parse).is_some()
}

/// Canonicalizes an execution backend ID (`"nola"` or a supported external agent alias).
pub fn canonical_execution_backend_id(raw: &str) -> Option<&'static str> {
    let normalized = raw.trim().to_ascii_lowercase();
    if normalized == "nola" {
        return Some("nola");
    }
    ExternalAgentId::parse(&normalized).map(ExternalAgentId::as_str)
}

/// Canonical human-readable display name for `"nola"` or any execution backend ID.
pub fn display_execution_backend_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("nola") {
        return "Nola".into();
    }
    if let Some(agent) = ExternalAgentId::parse(trimmed) {
        return agent.display_name().into();
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supported_external_agents_are_unique_and_parse_aliases() {
        assert_eq!(SUPPORTED_EXTERNAL_AGENTS.len(), 4);
        let mut seen = std::collections::HashSet::new();
        for spec in SUPPORTED_EXTERNAL_AGENTS {
            assert!(seen.insert(spec.canonical_id));
            assert_eq!(ExternalAgentId::parse(spec.canonical_id), Some(spec.id));
            assert_eq!(spec.id.spec().canonical_id, spec.canonical_id);
            for alias in spec.aliases {
                assert_eq!(ExternalAgentId::parse(alias), Some(spec.id));
            }
        }
        assert_eq!(ExternalAgentId::parse("open_code"), Some(ExternalAgentId::OpenCode));
        assert_eq!(ExternalAgentId::parse("agy"), Some(ExternalAgentId::Antigravity));
        assert_eq!(ExternalAgentId::parse("claude"), Some(ExternalAgentId::ClaudeCode));
        assert_eq!(ExternalAgentId::parse("nola"), None);
        assert_eq!(ExternalAgentId::parse("unknown"), None);
    }

    #[test]
    fn canonical_id_and_display_name_normalize_aliases() {
        assert_eq!(canonical_execution_backend_id("nola"), Some("nola"));
        assert_eq!(canonical_execution_backend_id("CLAUDE"), Some("claude_code"));
        assert_eq!(canonical_execution_backend_id("open_code"), Some("opencode"));
        assert_eq!(display_execution_backend_name("agy"), "Antigravity");
        assert_eq!(display_execution_backend_name("open_code"), "OpenCode");
        assert_eq!(display_execution_backend_name(""), "Nola");
    }
}
