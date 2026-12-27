// SPDX-License-Identifier: AGPL-3.0-only
//! Conversation-scoped tool capabilities shared by all runtimes.

use crate::{CapabilityDomain, ToolSpec};
use std::collections::BTreeSet;

/// Model-only guidance. The permission gates independently enforce tool access.
pub const WEB_DISABLED_GUIDANCE: &str = "Web search and browsing are disabled for this conversation. Do not use other tools to bypass this restriction. If asked to look something up or verify it online, say in the user's language that web access is off and you cannot verify it live. Distinguish prior knowledge or earlier sources from a fresh lookup. Never present a remembered URL as a verified source.";

/// Scope aliases must resolve identically in the model handler and grant key.
pub fn history_target<'a>(name: &str, args: &'a serde_json::Value) -> Option<&'a str> {
    let keys: &[&str] = match name {
        "conversation_history" => &["conversation_id"],
        "conversation_recall" => &["scope_id", "session_id"],
        _ => return None,
    };
    keys.iter().find_map(|key| {
        args.get(*key)?
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

pub struct Group {
    pub id: &'static str,
    pub tools: &'static [&'static str],
    pub context_kinds: &'static [&'static str],
}

pub const GROUPS: &[Group] = &[
    Group {
        id: "web",
        tools: &[
            "web_search",
            "web_fetch",
            "device_github_skill_find",
            "device_github_skill_install",
        ],
        context_kinds: &["web_retrieval"],
    },
    Group {
        id: "memory",
        tools: &[
            "memory_search",
            "conversation_history",
            "conversation_recall",
        ],
        context_kinds: &[
            "memory",
            "session_memory",
            "user_preference",
            "personal_intelligence",
        ],
    },
    Group {
        id: "files",
        tools: &["device_read_file", "device_write_file"],
        context_kinds: &["document"],
    },
    Group {
        id: "clipboard",
        tools: &["device_clipboard_read", "device_clipboard_write"],
        context_kinds: &[],
    },
    Group {
        id: "location",
        tools: &["device_get_location"],
        context_kinds: &[],
    },
    Group {
        id: "calendar",
        tools: &[
            "device_search_calendar_events",
            "device_create_calendar_event",
        ],
        context_kinds: &[],
    },
];

pub fn tool_blocked(groups: &BTreeSet<String>, name: &str) -> bool {
    GROUPS
        .iter()
        .any(|g| groups.contains(g.id) && g.tools.contains(&name))
}

pub fn spec_blocked(groups: &BTreeSet<String>, spec: &ToolSpec) -> bool {
    let group = match spec.domain {
        CapabilityDomain::FilesRead | CapabilityDomain::FilesWrite => Some("files"),
        CapabilityDomain::Browser | CapabilityDomain::Network => Some("web"),
        CapabilityDomain::Memory => Some("memory"),
        _ => None,
    };
    group.is_some_and(|g| groups.contains(g)) || tool_blocked(groups, &spec.schema.name)
}

/// None inherits the global catalog. An explicit empty set disables the category.
/// IDs, never labels or native tool aliases, survive renames and temporary outages.
#[derive(Clone, Default, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BotCapabilities {
    pub mcp: Option<BTreeSet<String>>,
    pub data_sources: Option<BTreeSet<String>>,
    pub skills: Option<BTreeSet<String>>,
}

impl BotCapabilities {
    pub fn inherits_all(&self) -> bool {
        self.mcp.is_none() && self.skills.is_none() && self.data_sources.is_none()
    }

    pub fn intersect(&mut self, parent: Self) {
        fn narrow(current: &mut Option<BTreeSet<String>>, limit: Option<BTreeSet<String>>) {
            if let Some(ids) = limit {
                match current {
                    Some(set) => set.retain(|id| ids.contains(id)),
                    None => *current = Some(ids),
                }
            }
        }
        narrow(&mut self.mcp, parent.mcp);
        narrow(&mut self.skills, parent.skills);
        narrow(&mut self.data_sources, parent.data_sources);
    }

    pub fn allows_mcp(&self, server: &str) -> bool {
        self.mcp.as_ref().is_none_or(|ids| ids.contains(server))
    }

    pub fn allows_skill(&self, id: &str) -> bool {
        self.skills.as_ref().is_none_or(|ids| ids.contains(id))
    }
}
