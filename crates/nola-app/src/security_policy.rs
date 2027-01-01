// SPDX-License-Identifier: AGPL-3.0-only
//! Unified SecurityPolicy single source of truth (`schema_version = 1`) persisted in SQLite KV
//! (`security_policy_v1`) and synchronized with `agent_settings`, `assistant_memory_default`,
//! `permission_rules`, `data_source` records, and runtime PII redaction.

use std::collections::{BTreeMap, HashSet};

use nola_llm::{set_pii_redaction_mode_override, PiiRedactionModeOverride};
use nola_store::Store;
use nola_types::{now_ms, PermissionProfile};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::{load_active_config, AppliedConfig, ConnectionConfig};
use crate::json_args::JsonValueExt;

pub use nola_engine::tool_policy::KV_SECURITY_POLICY;
pub const SECURITY_POLICY_SCHEMA_VERSION: u32 = 1;

pub use nola_types::DataTrustTier;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PiiRedactionMode {
    #[default]
    Auto,
    Always,
    Never,
}

impl PiiRedactionMode {
    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "always" => Ok(Self::Always),
            "never" => Ok(Self::Never),
            other => Err(format!(
                "invalid pii_redaction_mode '{other}': expected auto, always, or never"
            )),
        }
    }

    pub fn to_llm_override(self) -> PiiRedactionModeOverride {
        match self {
            Self::Auto => PiiRedactionModeOverride::Auto,
            Self::Always => PiiRedactionModeOverride::Always,
            Self::Never => PiiRedactionModeOverride::Never,
        }
    }
}

pub use nola_engine::tool_policy::{ToolDomainDecision, ToolDomainPolicies};
use nola_engine::tool_policy::SavedToolDomains;

const TOOL_DOMAINS: &[&str] = &["files", "shell", "network", "mcp", "browser_desktop", "external_agents"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionBoundaryItem {
    pub id: String,
    pub display_name: String,
    pub endpoint: String,
    pub is_local_or_lan: bool,
    pub trust_tier: DataTrustTier,
    pub pii_redacted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataSourcePrivacyItem {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub privacy: String,
    pub default_enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DataBoundaryPolicy {
    pub pii_redaction_mode: PiiRedactionMode,
    pub auto_recall_memory_default: bool,
    pub memory_host_allowed: bool,
    pub connection_trust_tiers: BTreeMap<String, DataTrustTier>,
    pub connections: Vec<ConnectionBoundaryItem>,
    pub data_sources: Vec<DataSourcePrivacyItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPolicySection {
    pub default_permission_profile: String,
    pub enable_local_dev_tools: bool,
    pub domain_policies: ToolDomainPolicies,
    /// What a client may offer for each type of tool.
    #[serde(default)]
    pub domain_choices: BTreeMap<String, Vec<ToolDomainDecision>>,
    pub default_workspace_dir: String,
    pub is_scratch_workspace: bool,
    pub allowed_dirs: Vec<String>,
    pub shared_root_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPermissionRule {
    pub id: String,
    pub action: String,
    pub tool_pattern: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resource_pattern: Option<String>,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    /// The pattern in facts that a client can put into words.
    #[serde(default)]
    pub covers: nola_engine::RuleCoverage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedRulesSection {
    pub permission_rules: Vec<SavedPermissionRule>,
    pub bash_prefixes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SecurityPolicySnapshot {
    pub schema_version: u32,
    pub data_boundary: DataBoundaryPolicy,
    pub tool_policy: ToolPolicySection,
    pub saved_rules: SavedRulesSection,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedSecurityPolicy {
    #[serde(default)]
    pii_redaction_mode: PiiRedactionMode,
    #[serde(default)]
    connection_trust_tiers: BTreeMap<String, DataTrustTier>,
    #[serde(flatten)]
    tools: SavedToolDomains,
}

fn domain_choices(domain: &str) -> Vec<ToolDomainDecision> {
    use ToolDomainDecision::{Allow, Ask, Deny};
    if domain == "external_agents" { vec![Allow, Deny] } else { vec![Allow, Ask, Deny] }
}

fn synthetic_rule_id(action: &str, tool_pattern: &str, resource_pattern: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(action.as_bytes());
    hasher.update(b"|");
    hasher.update(tool_pattern.as_bytes());
    hasher.update(b"|");
    hasher.update(resource_pattern.unwrap_or("").as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("rule:{hex}")
}

fn parse_saved_permission_rules(raw: Option<Value>) -> Vec<SavedPermissionRule> {
    let Some(val) = raw else {
        return Vec::new();
    };
    let items = val
        .as_array()
        .or_else(|| val.get("rules").and_then(Value::as_array));
    let Some(arr) = items else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(tool_pattern) = item
            .str_non_empty(&[
                "tool_pattern",
                "tool",
                "tool_name",
                "capability_pattern",
                "capability_id",
                "matcher",
            ])
            .map(ToString::to_string)
        else {
            continue;
        };
        let action = item
            .str_or(&["action", "decision"], "allow")
            .trim()
            .to_ascii_lowercase();
        let resource_pattern = item
            .str_any(&["resource_pattern", "resource", "pattern"])
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "*")
            .map(ToString::to_string);
        let id = item
            .str_non_empty(&["id"])
            .map(ToString::to_string)
            .unwrap_or_else(|| {
                synthetic_rule_id(&action, &tool_pattern, resource_pattern.as_deref())
            });
        let mut covers = nola_engine::describe_resource_pattern(resource_pattern.as_deref());
        if tool_pattern == "*" { covers.tool_domain = Some("any".into()); }
        out.push(SavedPermissionRule {
            covers,
            id,
            action,
            tool_pattern,
            resource_pattern,
            enabled: item.bool_any(&["enabled"]).unwrap_or(true),
            source: item.str_non_empty(&["source"]).map(ToString::to_string),
            created_at_ms: item.i64_any(&["created_at_ms"]),
        });
    }
    out
}

fn load_persisted(store: &Store) -> PersistedSecurityPolicy {
    store
        .get_kv(KV_SECURITY_POLICY)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value::<PersistedSecurityPolicy>(v).ok())
        .unwrap_or_default()
}

fn extract_grant_rule_fields(rec: &Value) -> Option<(String, String, Option<String>)> {
    let rule_obj = rec.get("rule");
    let tool_pattern = rule_obj
        .and_then(|r| {
            r.str_non_empty(&[
                "tool_pattern",
                "tool",
                "tool_name",
                "capability_pattern",
                "capability_id",
                "matcher",
            ])
        })
        .or_else(|| {
            rec.str_non_empty(&[
                "tool_pattern",
                "tool",
                "tool_name",
                "capability_pattern",
                "capability_id",
                "matcher",
            ])
        })?
        .to_string();
    let action = rule_obj
        .and_then(|r| r.str_non_empty(&["action", "decision"]))
        .unwrap_or_else(|| rec.str_or(&["action", "decision"], "allow"))
        .trim()
        .to_ascii_lowercase();
    let resource_pattern = rule_obj
        .and_then(|r| r.str_any(&["resource_pattern", "resource", "pattern"]))
        .or_else(|| rec.str_any(&["resource_pattern", "resource", "pattern"]))
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*")
        .map(ToString::to_string);
    Some((action, tool_pattern, resource_pattern))
}

fn parse_durable_permission_grant_rules(store: &Store) -> Vec<SavedPermissionRule> {
    let Ok(records) = store.list_module_records::<Value>("permission_grant") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rec in records {
        if rec.bool_any(&["active"]) == Some(false)
            || rec.get("deleted_at_ms").is_some_and(|v| !v.is_null())
        {
            continue;
        }
        let Some((action, tool_pattern, resource_pattern)) = extract_grant_rule_fields(&rec) else {
            continue;
        };
        let id = rec
            .str_non_empty(&["id", "grant_id"])
            .map(ToString::to_string)
            .unwrap_or_else(|| {
                synthetic_rule_id(&action, &tool_pattern, resource_pattern.as_deref())
            });
        let source = rec
            .str_non_empty(&["source"])
            .map(ToString::to_string)
            .or_else(|| {
                let scoped = rec
                    .str_non_empty(&["session_id", "conversation_id"])
                    .is_some_and(|s| s != "global");
                Some(if scoped {
                    "session_grant".to_string()
                } else {
                    "permission_grant".to_string()
                })
            });
        let mut covers = nola_engine::describe_resource_pattern(resource_pattern.as_deref());
        covers.one_chat = source.as_deref() == Some("session_grant");
        covers.automation = rec.str_non_empty(&["automation_name"]).map(ToString::to_string);
        covers.tool_domain = rec.str_non_empty(&["domain"]).filter(|domain| TOOL_DOMAINS.contains(domain))
            .or((tool_pattern == "*").then_some("any")).map(ToString::to_string);
        covers.workspace = covers.workspace.or_else(|| rec.str_non_empty(&["workspace_root"]).map(ToString::to_string));
        out.push(SavedPermissionRule {
            covers,
            id,
            action,
            tool_pattern,
            resource_pattern,
            enabled: true,
            source,
            created_at_ms: rec.i64_any(&["created_at_ms", "updated_at_ms"]),
        });
    }
    out
}

/// Clear in-memory `InteractionHub.session_grants` for specific conversations or all known sessions
/// without cancelling any pending user approval prompts.
pub(crate) fn clear_hub_session_grants(store: &Store, conv_ids: &[String], all_sessions: bool) {
    let hub = crate::shared_conversation_runtime().interactions();
    let mut targets: HashSet<String> = conv_ids
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty() && *s != "global")
        .map(|s| crate::runtime_state::resolve_canonical_session_id(store, s))
        .collect();
    if all_sessions {
        if let Ok(sessions) = store.list_sessions(10_000) {
            for s in sessions {
                if !s.id.trim().is_empty() {
                    targets.insert(s.id);
                }
            }
        }
    }
    for cid in targets {
        let _ = hub.cancel_conversation_for_run(&cid, Some("__revoke_grants_only__"), true);
    }
}

fn collect_string_array(val: Option<&Value>) -> Vec<String> {
    val.and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Load the unified `SecurityPolicySnapshot` (`schema_version = 1`) from SQLite KV,
/// active config, and stored data sources, and synchronize the runtime PII redaction override.
pub fn load_security_policy(store: &Store, config: &AppliedConfig) -> SecurityPolicySnapshot {
    let persisted = load_persisted(store);
    set_pii_redaction_mode_override(persisted.pii_redaction_mode.to_llm_override());

    let settings = store
        .get_kv("agent_settings")
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({}));

    let auto_recall_memory_default = nola_modules::memory::brings_memories(store, None);

    let default_permission_profile = settings
        .str_any(&["permission_profile", "permissionProfile"])
        .and_then(|s| PermissionProfile::parse_strict(s).ok())
        .unwrap_or(PermissionProfile::WorkspaceAuto)
        .as_canonical_str()
        .to_string();

    let enable_local_dev_tools = settings
        .bool_any(&["enable_local_dev_tools"])
        .unwrap_or(true);

    let default_workspace_dir = settings
        .str_non_empty(&["default_workspace_dir"])
        .unwrap_or("")
        .to_string();

    let shared_root_dirs = settings.as_object().map(saved_shared_roots).unwrap_or_default();
    let bash_prefixes = collect_string_array(settings.get("bash_prefixes"));

    let mut connections: Vec<ConnectionBoundaryItem> = Vec::new();
    let mut add_connection = |conn: &ConnectionConfig, name: Option<&str>| {
        if conn.id.is_empty() || connections.iter().any(|item| item.id == conn.id) { return; }
        let mut route = conn.declared_route("", false);
        route.data_tier = persisted.connection_trust_tiers.get(&conn.id).copied();
        // The same check that decides what a run sends.
        let trust_tier = route.data_tier.unwrap_or(if nola_modules::LocalModelProcessManager::may_receive_private_data(&route) {
            DataTrustTier::LocalTrusted
        } else {
            DataTrustTier::ControlledCloud
        });
        connections.push(ConnectionBoundaryItem {
            id: conn.id.clone(),
            display_name: crate::model_control::connections::normalize_chatgpt_connection_name(
                name.filter(|s| !s.trim().is_empty()).unwrap_or(&conn.id),
            ),
            endpoint: conn.endpoint.clone(),
            is_local_or_lan: nola_llm::is_local_or_lan_endpoint(&conn.endpoint),
            trust_tier,
            pii_redacted: nola_llm::redacts_pii(&conn.endpoint, route.data_tier),
        });
    };
    for conn in &config.llm.connections {
        add_connection(conn, config.connection_extras.get(&conn.id).and_then(|ex| ex.name.as_deref()));
    }
    for rec in store.list_module_records::<Value>("model_connection").unwrap_or_default() {
        if rec.get("deleted_at_ms").is_some_and(|v| !v.is_null()) { continue; }
        add_connection(&ConnectionConfig {
            id: rec.str_or(&["id"], "").to_owned(),
            endpoint: rec.str_or(&["base_url", "baseURL", "endpoint"], "").to_owned(),
            protocol: rec.str_non_empty(&["protocol", "wire_protocol", "wireProtocol"]).map(str::to_owned),
            ..Default::default()
        }, rec.str_non_empty(&["display_name", "name"]));
    }
    for item in crate::model_control::profiles::native_endpoints(store).unwrap_or_default() {
        add_connection(&ConnectionConfig {
            id: item.id, endpoint: item.address, protocol: Some(item.protocol), ..Default::default()
        }, Some(&item.name));
    }

    let mut data_sources = Vec::new();
    if let Ok(raw_sources) = store.list_module_records::<Value>("data_source") {
        for rec in raw_sources {
            if rec.get("deleted_at_ms").is_some_and(|v| !v.is_null()) {
                continue;
            }
            let Some(id) = rec.str_non_empty(&["id"]).map(ToString::to_string) else {
                continue;
            };
            let name = rec
                .str_non_empty(&["name", "title"])
                .unwrap_or(&id)
                .to_string();
            let kind = nola_modules::data_sources::connector_kind(rec.str_or(&["kind"], "http")).to_string();
            let privacy = nola_modules::source_access::source_privacy(&rec).to_owned();
            let default_enabled = rec.bool_any(&["default_enabled", "enabled"]).unwrap_or(false);
            data_sources.push(DataSourcePrivacyItem {
                id,
                name,
                kind,
                privacy,
                default_enabled,
            });
        }
    }

    let mut permission_rules =
        parse_saved_permission_rules(store.get_kv("permission_rules").ok().flatten());
    let mut seen_rule_ids: HashSet<String> =
        permission_rules.iter().map(|r| r.id.clone()).collect();
    for grant_rule in parse_durable_permission_grant_rules(store) {
        if seen_rule_ids.insert(grant_rule.id.clone()) {
            permission_rules.push(grant_rule);
        }
    }

    let memory_host_allowed = settings
        .bool_any(&["memory_host_allowed", "memoryHostAllowed"])
        .unwrap_or(true);
    let is_scratch_workspace = default_workspace_dir.trim().is_empty()
        || crate::web_api::is_scratch_workspace_path(std::path::Path::new(&default_workspace_dir));

    SecurityPolicySnapshot {
        schema_version: SECURITY_POLICY_SCHEMA_VERSION,
        data_boundary: DataBoundaryPolicy {
            pii_redaction_mode: persisted.pii_redaction_mode,
            auto_recall_memory_default,
            memory_host_allowed,
            connection_trust_tiers: persisted.connection_trust_tiers,
            connections,
            data_sources,
        },
        tool_policy: ToolPolicySection {
            default_permission_profile,
            enable_local_dev_tools,
            domain_policies: persisted.tools.in_effect(),
            domain_choices: TOOL_DOMAINS.iter().map(|&domain| (domain.to_string(), domain_choices(domain))).collect(),
            default_workspace_dir,
            is_scratch_workspace,
            allowed_dirs: shared_root_dirs.clone(),
            shared_root_dirs,
        },
        saved_rules: SavedRulesSection {
            permission_rules,
            bash_prefixes,
        },
    }
}

/// A change to the default folder and to the folders other devices may open.
/// Every settings route saves them here, so none of them reports a folder as
/// saved that Core would then not use.
pub(crate) struct FolderPatch { default: Option<String>, all: Option<Vec<String>>, add: Vec<String>, remove: Vec<String> }

/// `allowed_dirs` is the older name of the same list.
fn saved_shared_roots(settings: &serde_json::Map<String, Value>) -> Vec<String> {
    collect_string_array(settings.get("shared_root_dirs").filter(|roots| roots.is_array()).or_else(|| settings.get("allowed_dirs")))
}

impl FolderPatch {
    pub(crate) const FIELDS: [&'static str; 5] =
        ["default_workspace_dir", "shared_root_dirs", "allowed_dirs", "shared_root_dirs_add", "shared_root_dirs_remove"];

    pub(crate) fn read(sources: &[&Value]) -> Result<Self, (&'static str, String)> {
        let field = |names: &[&str]| sources.iter().find_map(|source| source.val_any(names));
        let list = |names: &[&str]| field(names).map(|value| {
            value.as_array().and_then(|items| items.iter().map(|item| Some(item.as_str()?.trim().to_string())).collect::<Option<Vec<_>>>())
                .map(|items| items.into_iter().filter(|item| !item.is_empty()).collect::<Vec<_>>())
                .ok_or_else(|| ("invalid_shared_root_dirs", format!("{} must be an array of directory paths", names[0])))
        }).transpose();
        let default = match sources.iter().find_map(|source| source.get("default_workspace_dir")) {
            None => None,
            Some(Value::Null) => Some(String::new()),
            Some(Value::String(path)) => Some(path.trim().to_string()),
            Some(_) => return Err(("invalid_workspace_path", "default_workspace_dir must be a string or null".into())),
        };
        if let Some(path) = default.as_deref().filter(|path| !path.is_empty()) { crate::web_api::validate_host_shared_root_candidate(path)?; }
        let mut all = list(&["shared_root_dirs", "allowed_dirs"])?;
        let mut add = list(&["shared_root_dirs_add"])?.unwrap_or_default();
        let mut remove = list(&["shared_root_dirs_remove"])?.unwrap_or_default();
        // The list it started from tells what this page changed. The rest may be older than what is saved.
        if let (Some(before), Some(wanted)) = (list(&["shared_root_dirs_baseline"])?, &all) {
            add.extend(wanted.iter().filter(|path| !before.contains(path)).cloned());
            remove.extend(before.into_iter().filter(|path| !wanted.contains(path)));
            all = None;
        }
        let valid = |paths: Vec<String>| paths.iter()
            .map(|path| crate::web_api::validate_host_shared_root_candidate(path).map(|found| found.display().to_string()))
            .collect::<Result<Vec<_>, _>>();
        Ok(Self { default, all: all.map(valid).transpose()?, add: valid(add)?, remove })
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.default.is_none() && self.all.is_none() && self.add.is_empty() && self.remove.is_empty()
    }

    pub(crate) fn apply(&self, settings: &mut serde_json::Map<String, Value>) {
        if let Some(path) = &self.default { settings.insert("default_workspace_dir".into(), json!(path)); }
        if self.all.is_none() && self.add.is_empty() && self.remove.is_empty() { return; }
        // A folder that is gone from the disk can still be taken off the list.
        let same = |path: &str| crate::web_api::validate_host_shared_root_candidate(path).map_or_else(|_| path.to_string(), |found| found.display().to_string());
        let removed: Vec<String> = self.remove.iter().map(|path| same(path)).collect();
        let saved = || saved_shared_roots(settings);
        let mut roots: Vec<String> = Vec::new();
        for path in self.all.clone().unwrap_or_else(saved).into_iter().filter(|path| !removed.contains(&same(path))).chain(self.add.iter().cloned()) {
            if !roots.iter().any(|root| same(root) == same(&path)) { roots.push(path); }
        }
        settings.insert("shared_root_dirs".into(), json!(roots));
        settings.insert("allowed_dirs".into(), json!(roots));
    }
}

/// Strictly validate and apply a partial patch to the unified `SecurityPolicy`.
/// All enum values and `PermissionProfile::parse_strict` are validated BEFORE any state mutation.
pub fn patch_security_policy(
    store: &Store,
    patch: &Value,
) -> Result<SecurityPolicySnapshot, (&'static str, String)> {
    let Some(root) = patch.as_object() else {
        return Err(("invalid_argument", "security policy patch must be a JSON object".into()));
    };

    let data_boundary = root.get("data_boundary").and_then(Value::as_object);
    let tool_policy = root.get("tool_policy").and_then(Value::as_object);
    let saved_rules = root.get("saved_rules").and_then(Value::as_object);

    // 1. Validate ALL fields strictly before mutating any state.
    let pii_redaction_mode = data_boundary
        .and_then(|o| o.get("pii_redaction_mode"))
        .or_else(|| root.get("pii_redaction_mode"))
        .map(|v| {
            let s = v.as_str().ok_or_else(|| {
                ("invalid_argument", "pii_redaction_mode must be a string".to_string())
            })?;
            PiiRedactionMode::parse_strict(s).map_err(|e| ("invalid_argument", e))
        })
        .transpose()?;

    let auto_recall_memory_default = data_boundary
        .and_then(|o| {
            o.get("auto_recall_memory_default")
                .or_else(|| o.get("memory_auto_recall"))
                .or_else(|| o.get("auto_recall_memory"))
        })
        .or_else(|| {
            root.get("auto_recall_memory_default")
                .or_else(|| root.get("memory_auto_recall"))
                .or_else(|| root.get("auto_recall_memory"))
        })
        .map(|v| {
            v.as_bool().ok_or_else(|| {
                (
                    "invalid_argument",
                    "auto_recall_memory_default must be a boolean".to_string(),
                )
            })
        })
        .transpose()?;

    let mut connection_trust_tiers_patch: Option<BTreeMap<String, DataTrustTier>> = None;
    if let Some(raw_tiers) = data_boundary
        .and_then(|o| o.get("connection_trust_tiers"))
        .or_else(|| root.get("connection_trust_tiers"))
    {
        let obj = raw_tiers.as_object().ok_or_else(|| {
            (
                "invalid_argument",
                "connection_trust_tiers must be an object".to_string(),
            )
        })?;
        let mut parsed = BTreeMap::new();
        for (k, v) in obj {
            let s = v.as_str().ok_or_else(|| {
                (
                    "invalid_argument",
                    format!("connection_trust_tiers.{k} must be a string"),
                )
            })?;
            let tier = DataTrustTier::parse_strict(s).map_err(|e| ("invalid_argument", e))?;
            parsed.insert(k.clone(), tier);
        }
        connection_trust_tiers_patch = Some(parsed);
    }

    let mut data_source_privacy_patch: BTreeMap<String, &'static str> = BTreeMap::new();
    if let Some(raw_ds_priv) = data_boundary
        .and_then(|o| o.get("data_source_privacy"))
        .or_else(|| root.get("data_source_privacy"))
    {
        let obj = raw_ds_priv.as_object().ok_or_else(|| {
            (
                "invalid_argument",
                "data_source_privacy must be an object".to_string(),
            )
        })?;
        for (ds_id, v) in obj {
            let s = v.as_str().ok_or_else(|| {
                (
                    "invalid_argument",
                    format!("data_source_privacy.{ds_id} must be a string"),
                )
            })?;
            let canonical = nola_modules::source_access::chosen_privacy(v).ok_or_else(|| (
                "invalid_argument", format!("invalid data source privacy '{s}': expected local-only or allow-cloud-context"),
            ))?;
            data_source_privacy_patch.insert(ds_id.clone(), canonical);
        }
    }

    let default_permission_profile = tool_policy
        .and_then(|o| {
            o.get("default_permission_profile")
                .or_else(|| o.get("permission_profile"))
        })
        .or_else(|| {
            root.get("default_permission_profile")
                .or_else(|| root.get("permission_profile"))
        })
        .map(|v| {
            let s = v.as_str().ok_or_else(|| {
                (
                    "invalid_argument",
                    "default_permission_profile must be a string".to_string(),
                )
            })?;
            PermissionProfile::parse_strict(s).map_err(|e| ("invalid_permission_profile", e))
        })
        .transpose()?;

    let enable_local_dev_tools = tool_policy
        .and_then(|o| {
            o.get("enable_local_dev_tools")
                .or_else(|| o.get("local_dev_tools_enabled"))
        })
        .or_else(|| {
            root.get("enable_local_dev_tools")
                .or_else(|| root.get("local_dev_tools_enabled"))
        })
        .map(|v| {
            v.as_bool().ok_or_else(|| {
                (
                    "invalid_argument",
                    "enable_local_dev_tools must be a boolean".to_string(),
                )
            })
        })
        .transpose()?;

    let mut domain_patch_fields: Vec<(&'static str, ToolDomainDecision)> = Vec::new();
    if let Some(raw_domains) = tool_policy
        .and_then(|o| o.get("domain_policies"))
        .or_else(|| root.get("domain_policies"))
    {
        let obj = raw_domains.as_object().ok_or_else(|| {
            (
                "invalid_argument",
                "domain_policies must be an object".to_string(),
            )
        })?;
        for (domain, val) in obj {
            let s = val.as_str().ok_or_else(|| {
                (
                    "invalid_argument",
                    format!("domain_policies.{domain} must be a string"),
                )
            })?;
            let decision =
                ToolDomainDecision::parse_strict(s).map_err(|e| ("invalid_argument", e))?;
            let canonical_domain = *TOOL_DOMAINS.iter().find(|&&known| known == domain)
                .ok_or_else(|| ("invalid_argument", format!("unknown tool domain '{domain}'")))?;
            if !domain_choices(canonical_domain).contains(&decision) {
                return Err(("invalid_argument", format!("tool domain '{domain}' does not support '{s}'")));
            }
            domain_patch_fields.push((canonical_domain, decision));
        }
    }

    let folders = FolderPatch::read(&[patch.get("tool_policy").unwrap_or(&Value::Null), patch])?;

    let parse_str_list = |v: &Value, field: &str| -> Result<Vec<String>, (&'static str, String)> {
        let arr = v.as_array().ok_or_else(|| {
            ("invalid_argument", format!("{field} must be an array of strings"))
        })?;
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let s = item.as_str().ok_or_else(|| {
                ("invalid_argument", format!("{field} entries must be strings"))
            })?;
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
        Ok(out)
    };

    // A page names the one it adds or removes. The whole list may be older than the saved one.
    let prefix_patch = |field: &str| saved_rules
        .and_then(|o| o.get(field))
        .or_else(|| root.get(field))
        .map(|v| parse_str_list(v, field))
        .transpose();
    let bash_prefixes = prefix_patch("bash_prefixes")?;
    let added_prefixes = prefix_patch("bash_prefixes_add")?.unwrap_or_default();
    let removed_prefixes = prefix_patch("bash_prefixes_remove")?.unwrap_or_default();

    // 2. All validations succeeded — apply mutations atomically inside a write transaction.
    let mut final_pii_mode = None;
    store
        .with_write_tx(|tx| {
            let mut persisted: PersistedSecurityPolicy = tx
                .get_kv(KV_SECURITY_POLICY)?
                .and_then(|v| serde_json::from_value(v).ok())
                .unwrap_or_default();

            if let Some(mode) = pii_redaction_mode {
                persisted.pii_redaction_mode = mode;
            }
            final_pii_mode = Some(persisted.pii_redaction_mode);

            if let Some(tiers) = &connection_trust_tiers_patch {
                for (k, v) in tiers {
                    persisted.connection_trust_tiers.insert(k.clone(), *v);
                }
            }

            for (domain, decision) in &domain_patch_fields {
                persisted.tools.explicit_domains.insert((*domain).to_string());
                let domains = &mut persisted.tools.domain_policies;
                match *domain {
                    "files" => domains.files = *decision,
                    "shell" => domains.shell = *decision,
                    "network" => domains.network = *decision,
                    "mcp" => domains.mcp = *decision,
                    "browser_desktop" => domains.browser_desktop = *decision,
                    "external_agents" => domains.external_agents = *decision,
                    _ => {}
                }
            }

            tx.set_kv(KV_SECURITY_POLICY, &serde_json::to_value(&persisted)?)?;

            let needs_settings_sync = default_permission_profile.is_some()
                || enable_local_dev_tools.is_some()
                || auto_recall_memory_default.is_some()
                || !folders.is_empty()
                || bash_prefixes.is_some()
                || !added_prefixes.is_empty()
                || !removed_prefixes.is_empty();

            if needs_settings_sync {
                let mut settings = tx.get_kv("agent_settings")?.unwrap_or_else(|| json!({}));
                let mut mirrored = json!({});
                if let Some(prof) = default_permission_profile {
                    mirrored["permission_profile"] = json!(prof.as_canonical_str());
                }
                if let Some(recall) = auto_recall_memory_default {
                    mirrored["auto_recall_memory"] = json!(recall);
                }
                crate::product_settings::project_agent_patch(tx, &mut settings, &mirrored)?;
                if let Some(obj) = settings.as_object_mut() {
                    if let Some(en) = enable_local_dev_tools {
                        obj.insert("enable_local_dev_tools".into(), json!(en));
                    }
                    folders.apply(obj);
                    let mut prefixes = bash_prefixes.clone().unwrap_or_else(|| collect_string_array(obj.get("bash_prefixes")));
                    prefixes.retain(|prefix| !removed_prefixes.contains(prefix));
                    for prefix in &added_prefixes {
                        if !prefixes.contains(prefix) { prefixes.push(prefix.clone()); }
                    }
                    if bash_prefixes.is_some() || !added_prefixes.is_empty() || !removed_prefixes.is_empty() {
                        obj.insert("bash_prefixes".into(), json!(prefixes));
                    }
                }
                tx.set_kv("agent_settings", &settings)?;
            }

            // A stale source in the same settings form invalidates the entire
            // change. Never write back a record read before the writer lock.
            for (id, &privacy) in &data_source_privacy_patch {
                let mut source = tx.get_module_record::<Value>("data_source", id)?
                    .filter(|row| row.is_object() && row["deleted_at_ms"].is_null())
                    .ok_or_else(|| nola_store::StoreError::Conflict(id.clone()))?;
                if nola_modules::source_access::source_privacy(&source) == privacy {
                    continue;
                }
                let revision = source["revision"].as_u64().unwrap_or(1).max(1);
                if revision >= i64::MAX as u64 {
                    return Err(nola_store::StoreError::Conflict(id.clone()));
                }
                source["privacy"] = json!(privacy);
                source["updated_at_ms"] = json!(now_ms());
                source["revision"] = json!(revision + 1);
                tx.put_module_record("data_source", id, &source)?;
            }
            Ok(())
        })
        .map_err(|e| match e {
            nola_store::StoreError::Conflict(id) => ("conflict", id),
            _ => ("storage_error", e.to_string()),
        })?;

    if let Some(mode) = final_pii_mode {
        set_pii_redaction_mode_override(mode.to_llm_override());
    }

    let cfg = load_active_config(store);
    Ok(load_security_policy(store, &cfg))
}

/// Revoke a single saved permission rule by ID or tool/pattern, or clear all saved permission
/// rules and durable/session grants when `rule_id` is `None`.
pub fn revoke_permission_rule(
    store: &Store,
    rule_id: Option<&str>,
) -> Result<SecurityPolicySnapshot, (&'static str, String)> {
    let target = rule_id.map(str::trim).filter(|s| !s.is_empty());
    let mut removed_kv_rules: Vec<(String, Option<String>)> = Vec::new();
    let mut clear_all_hub_grants = target.is_none();

    store
        .with_write_tx(|tx| {
            let Some(target_id) = target else {
                tx.set_kv("permission_rules", &json!([]))?;
                return Ok(());
            };
            let existing = tx.get_kv("permission_rules")?.unwrap_or_else(|| json!([]));
            let mut updated = existing.clone();
            let arr_opt = if updated.is_array() {
                updated.as_array_mut()
            } else if updated.get("rules").is_some_and(|v| v.is_array()) {
                updated.get_mut("rules").and_then(Value::as_array_mut)
            } else {
                None
            };
            if let Some(arr) = arr_opt {
                arr.retain(|item| {
                    let stored_id = item.str_non_empty(&["id"]);
                    let tool_pattern = item
                        .str_non_empty(&[
                            "tool_pattern",
                            "tool",
                            "tool_name",
                            "capability_pattern",
                            "capability_id",
                            "matcher",
                        ])
                        .unwrap_or("");
                    let action = item
                        .str_or(&["action", "decision"], "allow")
                        .trim()
                        .to_ascii_lowercase();
                    let resource_pattern = item
                        .str_any(&["resource_pattern", "resource", "pattern"])
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && *s != "*");
                    let synth = synthetic_rule_id(&action, tool_pattern, resource_pattern);
                    let matched = stored_id == Some(target_id)
                        || synth == target_id
                        || (!tool_pattern.is_empty() && tool_pattern == target_id);
                    if matched {
                        removed_kv_rules.push((
                            tool_pattern.to_string(),
                            resource_pattern.map(ToString::to_string),
                        ));
                        clear_all_hub_grants = true;
                        false
                    } else {
                        true
                    }
                });
                tx.set_kv("permission_rules", &updated)?;
            }
            Ok(())
        })
        .map_err(|e| ("storage_error", e.to_string()))?;

    let mut affected_convs: Vec<String> = Vec::new();
    let matches_grant_record = |rec_key: Option<&str>, rec: &Value, target_id: &str| -> bool {
        if rec_key == Some(target_id) || rec.str_non_empty(&["id", "grant_id"]) == Some(target_id) {
            return true;
        }
        if let Some((action, tool_pattern, resource_pattern)) = extract_grant_rule_fields(rec) {
            if tool_pattern == target_id
                || synthetic_rule_id(&action, &tool_pattern, resource_pattern.as_deref())
                    == target_id
            {
                return true;
            }
            if removed_kv_rules.iter().any(|(tp, rp)| {
                !tp.is_empty() && tp == &tool_pattern && rp.as_deref() == resource_pattern.as_deref()
            }) {
                return true;
            }
        }
        false
    };

    // 1. Delete matching durable `module_records("permission_grant")` records.
    if let Ok(records) = store.list_module_records::<Value>("permission_grant") {
        for rec in records {
            let Some(rec_id) = rec
                .str_non_empty(&["id", "grant_id"])
                .map(ToString::to_string)
            else {
                continue;
            };
            match target {
                None => {
                    if let Some(cid) = rec.str_non_empty(&["session_id", "conversation_id"]) {
                        affected_convs.push(cid.to_string());
                    }
                    let _ = store.delete_module_record("permission_grant", &rec_id);
                }
                Some(target_id) => {
                    if matches_grant_record(Some(&rec_id), &rec, target_id) {
                        if let Some(cid) = rec.str_non_empty(&["session_id", "conversation_id"]) {
                            if cid == "global" {
                                clear_all_hub_grants = true;
                            } else {
                                affected_convs.push(cid.to_string());
                            }
                        } else {
                            clear_all_hub_grants = true;
                        }
                        let _ = store.delete_module_record("permission_grant", &rec_id);
                    }
                }
            }
        }
    }

    // 2. Delete matching `conv_grants:*` KV entries.
    if let Ok(conv_grant_entries) = store.list_kv_prefix("conv_grants:") {
        for (kv_key, val) in conv_grant_entries {
            let cid = kv_key.trim_start_matches("conv_grants:");
            match target {
                None => {
                    if !cid.is_empty() && cid != "global" {
                        affected_convs.push(cid.to_string());
                    }
                    let _ = store.delete_kv(&kv_key);
                }
                Some(target_id) => {
                    let Some(mut arr) = val.as_array().cloned() else {
                        continue;
                    };
                    let before = arr.len();
                    arr.retain(|item| !matches_grant_record(None, item, target_id));
                    if arr.len() < before {
                        if cid == "global" {
                            clear_all_hub_grants = true;
                        } else if !cid.is_empty() {
                            affected_convs.push(cid.to_string());
                        }
                        if arr.is_empty() {
                            let _ = store.delete_kv(&kv_key);
                        } else {
                            let _ = store.set_kv(&kv_key, &Value::Array(arr));
                        }
                    }
                }
            }
        }
    }

    // 3. Immediately clear in-memory `InteractionHub.session_grants` so revocations take effect now.
    clear_hub_session_grants(store, &affected_convs, clear_all_hub_grants);

    let cfg = load_active_config(store);
    Ok(load_security_policy(store, &cfg))
}
