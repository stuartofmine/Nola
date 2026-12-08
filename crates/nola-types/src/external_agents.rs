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

/// Vendor-recommended install command for an external agent CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallCommandSpec {
    pub via: &'static str,
    pub command: &'static str,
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

impl ExternalAgentSpec {
    /// Vendor-official install commands for the target OS (`"macos"`, `"linux"`, `"windows"`).
    pub fn install_commands_for_os(&self, os: &str) -> Vec<InstallCommandSpec> {
        match (self.id, os) {
            (ExternalAgentId::Codex, "windows") => vec![InstallCommandSpec {
                via: "powershell",
                command: r#"powershell -ExecutionPolicy ByPass -c "irm https://chatgpt.com/codex/install.ps1 | iex""#,
            }],
            (ExternalAgentId::Codex, "macos") => vec![
                InstallCommandSpec {
                    via: "script",
                    command: "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
                },
                InstallCommandSpec {
                    via: "brew",
                    command: "brew install --cask codex",
                },
            ],
            (ExternalAgentId::Codex, _) => vec![InstallCommandSpec {
                via: "script",
                command: "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            }],
            (ExternalAgentId::ClaudeCode, "windows") => vec![InstallCommandSpec {
                via: "powershell",
                command: "irm https://claude.ai/install.ps1 | iex",
            }],
            (ExternalAgentId::ClaudeCode, _) => vec![InstallCommandSpec {
                via: "script",
                command: "curl -fsSL https://claude.ai/install.sh | bash",
            }],
            (ExternalAgentId::OpenCode, "windows") => Vec::new(),
            (ExternalAgentId::OpenCode, _) => vec![InstallCommandSpec {
                via: "script",
                command: "curl -fsSL https://opencode.ai/v2/install | bash",
            }],
            (ExternalAgentId::Antigravity, _) => vec![InstallCommandSpec {
                via: "url",
                command: "https://antigravity.google/download",
            }],
        }
    }

    /// Vendor-official install commands for the current host OS.
    pub fn install_commands(&self) -> Vec<InstallCommandSpec> {
        self.install_commands_for_os(std::env::consts::OS)
    }
}

/// Extract the first `MAJOR.MINOR.PATCH` semver token from CLI `--version` output
/// (ignoring leading warning lines such as `codex-cli`'s PATH alias notice).
pub fn extract_semver(raw: &str) -> Option<String> {
    for token in raw.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-')) {
        let trimmed = token.trim_start_matches(['v', 'V']);
        let core = trimmed.split('-').next().unwrap_or("");
        let mut parts = core.split('.');
        let (Some(maj), Some(min), Some(pat), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            continue;
        };
        if !maj.is_empty()
            && !min.is_empty()
            && !pat.is_empty()
            && maj.bytes().all(|b| b.is_ascii_digit())
            && min.bytes().all(|b| b.is_ascii_digit())
            && pat.bytes().all(|b| b.is_ascii_digit())
        {
            return Some(format!("{maj}.{min}.{pat}"));
        }
    }
    None
}

/// Returns true if `version` is a valid semver >= `min_version`.
pub fn semver_at_least(version: &str, min_version: &str) -> bool {
    let parse_triple = |s: &str| -> Option<(u64, u64, u64)> {
        let clean = extract_semver(s)?;
        let mut it = clean.split('.');
        Some((
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
            it.next()?.parse().ok()?,
        ))
    };
    match (parse_triple(version), parse_triple(min_version)) {
        (Some(v), Some(m)) => v >= m,
        _ => false,
    }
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

    #[test]
    fn extract_semver_and_compare_handles_real_cli_outputs() {
        assert_eq!(
            extract_semver("WARNING: PATH alias exists\ncodex-cli 0.174.0\n"),
            Some("0.174.0".into())
        );
        assert_eq!(extract_semver("1.5.25\n"), Some("1.5.25".into()));
        assert_eq!(
            extract_semver("2.1.12 (Claude Code)"),
            Some("2.1.12".into())
        );
        assert_eq!(extract_semver("opencode v1.2.3-beta.1"), Some("1.2.3".into()));
        assert_eq!(extract_semver("no version here"), None);
        assert!(semver_at_least("1.5.25", "1.5.22"));
        assert!(semver_at_least("1.5.22", "1.5.22"));
        assert!(!semver_at_least("1.5.21", "1.5.22"));
        assert!(!semver_at_least("unknown", "1.5.22"));
    }

    #[test]
    fn install_commands_exist_for_all_supported_agents() {
        for spec in SUPPORTED_EXTERNAL_AGENTS {
            assert!(
                !spec.install_commands_for_os("macos").is_empty(),
                "expected macos install command for {}",
                spec.canonical_id
            );
        }
    }
}
