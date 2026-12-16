// SPDX-License-Identifier: Apache-2.0
//! Conversation-scoped tool capabilities shared by all runtimes.

use crate::{CapabilityDomain, ToolSpec};
use std::collections::BTreeSet;

/// Model-only guidance. The permission gates independently enforce tool access.
pub const WEB_DISABLED_GUIDANCE: &str = "Web search and browsing are disabled for this conversation. Do not use other tools to bypass this restriction. If asked to look something up or verify it online, say in the user's language that web access is off and you cannot verify it live. Distinguish prior knowledge or earlier sources from a fresh lookup. Never present a remembered URL as a verified source.";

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
        tools: &["memory_search"],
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
