// SPDX-License-Identifier: AGPL-3.0-only
//! Single source of truth for supported external execution-agent backends across
//! Rust Core, CLI/TUI, Web/Windows, macOS, iOS, and Android.

use serde::{Deserialize, Serialize};

/// Canonical identifier for a supported external CLI execution agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalAgentId {
    Codex,
    ClaudeCode,
    #[serde(rename = "antigravity", alias = "antigravity_cli", alias = "antigravity-cli", alias = "agy")]
    Antigravity,
    #[serde(rename = "opencode", alias = "open_code", alias = "open-code")]
    OpenCode,
    #[serde(rename = "dsh", alias = "deepseek_harness", alias = "deepseek-harness")]
    Dsh,
    #[serde(rename = "cursor_agent", alias = "cursor-agent", alias = "cursor_cli", alias = "cursor-cli", alias = "cursor")]
    CursorAgent,
    #[serde(rename = "kimi_code", alias = "kimi-code", alias = "kimi", alias = "kimi_cli", alias = "kimi-cli")]
    KimiCode,
    #[serde(rename = "qwen_code", alias = "qwen-code", alias = "qwen")]
    QwenCode,
    #[serde(rename = "copilot_cli", alias = "copilot-cli", alias = "github_copilot", alias = "copilot")]
    CopilotCli,
    #[serde(rename = "goose", alias = "goose_cli", alias = "goose-cli")]
    Goose,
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
    pub accent_light: &'static str,
    pub accent_dark: &'static str,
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
            (ExternalAgentId::Dsh, _) => vec![InstallCommandSpec {
                via: "npm",
                command: "npm install -g @deepseek-ai/dsh@latest",
            }],
            (ExternalAgentId::CursorAgent, "windows") => vec![InstallCommandSpec {
                via: "powershell",
                command: r#"irm 'https://cursor.com/install?win32=true' | iex"#,
            }],
            (ExternalAgentId::CursorAgent, _) => vec![InstallCommandSpec {
                via: "script",
                command: "curl https://cursor.com/install -fsS | bash",
            }],
            (ExternalAgentId::KimiCode, "windows") => vec![InstallCommandSpec {
                via: "powershell",
                command: "irm https://code.kimi.com/kimi-code/install.ps1 | iex",
            }],
            (ExternalAgentId::KimiCode, _) => vec![InstallCommandSpec {
                via: "script",
                command: "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash",
            }],
            (ExternalAgentId::QwenCode, _) => vec![InstallCommandSpec {
                via: "npm",
                command: "npm install -g @qwen-code/qwen-code@latest",
            }],
            (ExternalAgentId::CopilotCli, "macos") => vec![
                InstallCommandSpec {
                    via: "brew",
                    command: "brew install copilot-cli",
                },
                InstallCommandSpec {
                    via: "npm",
                    command: "npm install -g @github/copilot@latest",
                },
            ],
            (ExternalAgentId::CopilotCli, _) => vec![InstallCommandSpec {
                via: "npm",
                command: "npm install -g @github/copilot@latest",
            }],
            (ExternalAgentId::Goose, "macos") => vec![
                InstallCommandSpec {
                    via: "brew",
                    command: "brew install block-goose-cli",
                },
                InstallCommandSpec {
                    via: "script",
                    command: "curl -fsSL https://github.com/block/goose/releases/download/stable/download_cli.sh | bash",
                },
            ],
            (ExternalAgentId::Goose, "windows") => Vec::new(),
            (ExternalAgentId::Goose, _) => vec![InstallCommandSpec {
                via: "script",
                command: "curl -fsSL https://github.com/block/goose/releases/download/stable/download_cli.sh | bash",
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
        accent_light: "#0d9488",
        accent_dark: "#2dd4bf",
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
        accent_light: "#c96442",
        accent_dark: "#e88b68",
    },
    ExternalAgentSpec {
        id: ExternalAgentId::Antigravity,
        canonical_id: "antigravity",
        display_name: "Antigravity CLI",
        binary_name: "agy",
        binary_env_override: Some("NOLA_AGY_BIN"),
        aliases: &["antigravity", "antigravity_cli", "antigravity-cli", "agy"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
        accent_light: "#4f46e5",
        accent_dark: "#818cf8",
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
        accent_light: "#6366f1",
        accent_dark: "#a5b4fc",
    },
    ExternalAgentSpec {
        id: ExternalAgentId::Dsh,
        canonical_id: "dsh",
        display_name: "DeepSeek Harness",
        binary_name: "dsh",
        binary_env_override: Some("NOLA_DSH_BIN"),
        aliases: &["dsh", "deepseek_harness", "deepseek-harness"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
        accent_light: "#4d6bfe",
        accent_dark: "#7c94ff",
    },
    ExternalAgentSpec {
        id: ExternalAgentId::CursorAgent,
        canonical_id: "cursor_agent",
        display_name: "Cursor Agent",
        binary_name: "cursor-agent",
        binary_env_override: Some("NOLA_CURSOR_AGENT_BIN"),
        aliases: &["cursor_agent", "cursor-agent", "cursor_cli", "cursor-cli", "cursor"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
        accent_light: "#0284c7",
        accent_dark: "#38bdf8",
    },
    ExternalAgentSpec {
        id: ExternalAgentId::KimiCode,
        canonical_id: "kimi_code",
        display_name: "Kimi Code",
        binary_name: "kimi",
        binary_env_override: Some("NOLA_KIMI_BIN"),
        aliases: &["kimi_code", "kimi-code", "kimi", "kimi_cli", "kimi-cli"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
        accent_light: "#0891b2",
        accent_dark: "#22d3ee",
    },
    ExternalAgentSpec {
        id: ExternalAgentId::QwenCode,
        canonical_id: "qwen_code",
        display_name: "Qwen Code",
        binary_name: "qwen",
        binary_env_override: Some("NOLA_QWEN_BIN"),
        aliases: &["qwen_code", "qwen-code", "qwen"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
        accent_light: "#7c3aed",
        accent_dark: "#c084fc",
    },
    ExternalAgentSpec {
        id: ExternalAgentId::CopilotCli,
        canonical_id: "copilot_cli",
        display_name: "GitHub Copilot CLI",
        binary_name: "copilot",
        binary_env_override: Some("NOLA_COPILOT_BIN"),
        aliases: &["copilot_cli", "copilot-cli", "github_copilot", "copilot"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
        accent_light: "#2563eb",
        accent_dark: "#60a5fa",
    },
    ExternalAgentSpec {
        id: ExternalAgentId::Goose,
        canonical_id: "goose",
        display_name: "Goose",
        binary_name: "goose",
        binary_env_override: Some("NOLA_GOOSE_BIN"),
        aliases: &["goose", "goose_cli", "goose-cli"],
        supports_permission_bridge: false,
        supports_cancel: true,
        supports_resume: true,
        accent_light: "#d97706",
        accent_dark: "#fbbf24",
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
            Self::Dsh => &SUPPORTED_EXTERNAL_AGENTS[4],
            Self::CursorAgent => &SUPPORTED_EXTERNAL_AGENTS[5],
            Self::KimiCode => &SUPPORTED_EXTERNAL_AGENTS[6],
            Self::QwenCode => &SUPPORTED_EXTERNAL_AGENTS[7],
            Self::CopilotCli => &SUPPORTED_EXTERNAL_AGENTS[8],
            Self::Goose => &SUPPORTED_EXTERNAL_AGENTS[9],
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
