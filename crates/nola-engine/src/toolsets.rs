// SPDX-License-Identifier: AGPL-3.0-only
//! Toolset membership and runtime filtering for parent and expert turns.
use std::collections::{BTreeMap, BTreeSet};

use nola_store::{Store, StoreError};
use nola_tools::ToolRegistry;
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const KIND_TOOLSET: &str = "toolsets";

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolsetActivationMode {
    AlwaysActive,
    #[default]
    OnDemand,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolsetDef {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_toolset_icon")]
    pub icon: String,
    #[serde(default)]
    pub builtin_preset: bool,
    #[serde(default)]
    pub builtin_tools: Vec<String>,
    #[serde(default)]
    pub mcp_servers: Vec<String>,
    #[serde(default)]
    pub custom_tool_ids: Vec<String>,
    #[serde(default)]
    pub excluded_tools: Vec<String>,
    #[serde(default)]
    pub activation_mode: ToolsetActivationMode,
    #[serde(default)]
    pub read_only_only: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub updated_at_ms: i64,
}

fn default_toolset_icon() -> String {
    "wrench".into()
}

pub fn built_in_toolset_presets() -> Vec<ToolsetDef> {
    vec![
        ToolsetDef {
            id: "preset_readonly_code_audit".into(),
            name: "Read-only Code Audit".into(),
            description: "Inspect repository files and search code and symbols using read-only tools.".into(),
            icon: "shield".into(),
            builtin_preset: true,
            builtin_tools: vec![
                "read_file".into(),
                "glob".into(),
                "grep".into(),
                "list_dir".into(),
                "codebase_search".into(),
                "codebase_text_search".into(),
                "codebase_read_symbol".into(),
            ],
            mcp_servers: Vec::new(),
            custom_tool_ids: Vec::new(),
            excluded_tools: vec!["bash".into(), "write_file".into(), "edit_file".into(), "delete_file".into()],
            activation_mode: ToolsetActivationMode::AlwaysActive,
            read_only_only: true,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        ToolsetDef {
            id: "preset_fullstack_dev".into(),
            name: "Full-Stack Engineering".into(),
            description: "Complete local coding workflow: file edits, sandboxed shell builds/tests, git review, and code intelligence.".into(),
            icon: "terminal".into(),
            builtin_preset: true,
            builtin_tools: vec![
                "read_file".into(),
                "write_file".into(),
                "edit_file".into(),
                "multi_edit_file".into(),
                "glob".into(),
                "grep".into(),
                "bash".into(),
                "bash_control".into(),
                "git".into(),
                "codebase_search".into(),
            ],
            mcp_servers: Vec::new(),
            custom_tool_ids: Vec::new(),
            excluded_tools: Vec::new(),
            activation_mode: ToolsetActivationMode::AlwaysActive,
            read_only_only: false,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        ToolsetDef {
            id: "preset_research_web".into(),
            name: "Web & Knowledge Research".into(),
            description: "Search the web, fetch articles, query data sources, and synthesize long-term knowledge.".into(),
            icon: "globe".into(),
            builtin_preset: true,
            builtin_tools: vec![
                "web_search".into(),
                "web_fetch".into(),
                "memory_search".into(),
                "memory_save".into(),
                "document_search".into(),
            ],
            mcp_servers: Vec::new(),
            custom_tool_ids: Vec::new(),
            excluded_tools: vec!["bash".into(), "computer".into()],
            activation_mode: ToolsetActivationMode::OnDemand,
            read_only_only: false,
            enabled: true,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
    ]
}

pub fn list_toolsets(store: &Store) -> Result<Vec<ToolsetDef>, StoreError> {
    let mut by_id: BTreeMap<String, ToolsetDef> = BTreeMap::new();
    for preset in built_in_toolset_presets() {
        by_id.insert(preset.id.clone(), preset);
    }
    let user_sets: Vec<ToolsetDef> = store.list_module_records(KIND_TOOLSET)?;
    for ts in user_sets {
        by_id.insert(ts.id.clone(), ts);
    }
    let mut out: Vec<ToolsetDef> = by_id.into_values().collect();
    out.sort_by(|a, b| {
        b.builtin_preset
            .cmp(&a.builtin_preset)
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(out)
}

/// Apply after every provider has registered. Membership is a union, constraints
/// accumulate. A missing/disabled selection must never expand the tool catalog.
const MISSING_SET: &str = "No tools are available in this turn: a toolset chosen for this conversation was deleted or turned off. If the request needs tools, say so and ask the user to choose another toolset or the default tools in this conversation's access settings.";

pub fn apply_active_toolsets(store: &Store, registry: &mut ToolRegistry, ids: &[String]) {
    if ids.is_empty() {
        return;
    }
    let sets = list_toolsets(store).unwrap_or_default();
    let mut builtin = BTreeSet::new();
    let mut custom = BTreeSet::new();
    let mut servers = BTreeSet::new();
    let mut excluded = BTreeSet::new();
    let mut read_only = false;
    for id in ids {
        let Some(set) = sets.iter().find(|s| s.enabled && s.id == *id) else {
            // Never fall back to every tool: the set may have been there to restrict them.
            *registry = ToolRegistry::default();
            registry.withheld = Some(MISSING_SET);
            return;
        };
        builtin.extend(set.builtin_tools.iter().map(String::as_str));
        custom.extend(set.custom_tool_ids.iter().map(String::as_str));
        servers.extend(set.mcp_servers.iter().map(String::as_str));
        excluded.extend(set.excluded_tools.iter().map(String::as_str));
        read_only |= set.read_only_only;
    }
    // Existing exclusion-only sets are filters over the full catalog.
    let restrict = !(builtin.is_empty() && custom.is_empty() && servers.is_empty());
    for spec in registry.all_specs() {
        let name = spec.schema.name.as_str();
        let Some(handler) = registry.get(name) else {
            continue;
        };
        let included = if let Some((server, _, _)) = handler.mcp_identity() {
            servers.contains(server)
        } else if let Some(id) = handler.custom_tool_id() {
            custom.contains(id)
        } else {
            builtin.contains(name)
        };
        if excluded.contains(name)
            || (name != "tool_search"
                && ((read_only && !spec.read_only) || (restrict && !included)))
        {
            registry.unregister(name);
        }
    }
}

pub fn expert_toolset_ids(settings: &Value) -> Vec<String> {
    settings
        .pointer("/defaults/toolsetIds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

pub fn conversation_toolset_ids(draft: &Value, meta: &Value) -> Vec<String> {
    draft
        .get("active_toolset_ids")
        .or_else(|| meta.get("activeToolsetIds"))
        .or_else(|| meta.get("active_toolset_ids"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
        .collect()
}
