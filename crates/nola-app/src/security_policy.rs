// SPDX-License-Identifier: Apache-2.0
//! Unified SecurityPolicy single source of truth (`schema_version = 1`) persisted in SQLite KV
//! (`security_policy_v1`) and synchronized with `agent_settings`, `assistant_memory_default`,
//! `assistant_retrieval_default`, `permission_rules`, `data_source` records, and runtime PII redaction.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use nola_engine::EffectivePolicy;
use nola_llm::{set_pii_redaction_mode_override, PiiRedactionModeOverride};
use nola_store::Store;
use nola_types::{now_ms, PermissionAction, PermissionProfile, PermissionRule, RuleScope};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::{load_active_config, AppliedConfig};
use crate::json_args::JsonValueExt;

pub const KV_SECURITY_POLICY: &str = "security_policy_v1";
pub const SECURITY_POLICY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataTrustTier {
    LocalTrusted,
    ControlledCloud,
    StrictIsolated,
}

impl DataTrustTier {
    pub fn parse_strict(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "local_trusted" => Ok(Self::LocalTrusted),
            "controlled_cloud" => Ok(Self::ControlledCloud),
            "strict_isolated" => Ok(Self::StrictIsolated),
            other => Err(format!(
                "invalid data trust tier '{other}': expected local_trusted, controlled_cloud, or strict_isolated"
            )),
        }
    }
}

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
            other => Err(format!(
                "invalid tool domain decision '{other}': expected allow, ask, or deny"
            )),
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
    pub retrieval_default: Value,
    pub connection_trust_tiers: BTreeMap<String, DataTrustTier>,
    pub connections: Vec<ConnectionBoundaryItem>,
    pub data_sources: Vec<DataSourcePrivacyItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPolicySection {
    pub default_permission_profile: String,
    pub enable_local_dev_tools: bool,
    pub domain_policies: ToolDomainPolicies,
    pub default_workspace_dir: String,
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
    #[serde(default)]
    domain_policies: ToolDomainPolicies,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    explicit_domains: BTreeSet<String>,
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
        out.push(SavedPermissionRule {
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

pub(crate) fn load_explicit_domain_policies(store: &Store) -> BTreeSet<String> {
    load_persisted(store).explicit_domains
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
        out.push(SavedPermissionRule {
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
        .map(ToString::to_string)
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

fn normalize_data_source_privacy(raw: &str) -> Result<&'static str, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "local-only" | "local_only" | "local" => Ok("local-only"),
        "allow-cloud-context" | "allow_cloud_context" | "cloud" => Ok("allow-cloud-context"),
        other => Err(format!(
            "invalid data source privacy '{other}': expected local-only or allow-cloud-context"
        )),
    }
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

    let auto_recall_memory_default = store
        .get_kv("assistant_memory_default")
        .ok()
        .flatten()
        .and_then(|v| v.bool_any(&["enabled"]).or_else(|| v.as_bool()))
        .or_else(|| settings.bool_any(&["auto_recall_memory"]))
        .unwrap_or(true);

    let retrieval_default = store
        .get_kv("assistant_retrieval_default")
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({"mode": "auto"}));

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

    let allowed_dirs = collect_string_array(settings.get("allowed_dirs"));
    let shared_root_dirs = collect_string_array(settings.get("shared_root_dirs"));
    let bash_prefixes = collect_string_array(settings.get("bash_prefixes"));

    let mut connections = Vec::new();
    let mut seen_conn_ids = std::collections::HashSet::new();
    for conn in &config.llm.connections {
        let id = conn.id.trim().to_string();
        if id.is_empty() || !seen_conn_ids.insert(id.clone()) {
            continue;
        }
        let raw_name = config
            .connection_extras
            .get(&id)
            .and_then(|ex| ex.name.as_deref())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(&id);
        let display_name = crate::daemon::domain::normalize_chatgpt_connection_name(raw_name);
        let is_local_or_lan = nola_llm::is_local_or_lan_endpoint(&conn.endpoint);
        let trust_tier = persisted
            .connection_trust_tiers
            .get(&id)
            .copied()
            .unwrap_or(if is_local_or_lan {
                DataTrustTier::LocalTrusted
            } else {
                DataTrustTier::ControlledCloud
            });
        let pii_redacted = match persisted.pii_redaction_mode {
            PiiRedactionMode::Always => true,
            PiiRedactionMode::Never => false,
            PiiRedactionMode::Auto => !is_local_or_lan,
        };
        connections.push(ConnectionBoundaryItem {
            id,
            display_name,
            endpoint: conn.endpoint.clone(),
            is_local_or_lan,
            trust_tier,
            pii_redacted,
        });
    }

    if let Ok(stored_conns) = store.list_module_records::<Value>("model_connection") {
        for rec in stored_conns {
            if rec.get("deleted_at_ms").is_some_and(|v| !v.is_null()) {
                continue;
            }
            let Some(id) = rec.str_non_empty(&["id"]).map(ToString::to_string) else {
                continue;
            };
            if !seen_conn_ids.insert(id.clone()) {
                continue;
            }
            let raw_name = rec.str_non_empty(&["display_name", "name"]).unwrap_or(&id);
            let display_name = crate::daemon::domain::normalize_chatgpt_connection_name(raw_name);
            let endpoint = rec
                .str_or(&["base_url", "baseURL", "endpoint"], "")
                .to_string();
            let is_local_or_lan = nola_llm::is_local_or_lan_endpoint(&endpoint);
            let trust_tier = persisted
                .connection_trust_tiers
                .get(&id)
                .copied()
                .unwrap_or(if is_local_or_lan {
                    DataTrustTier::LocalTrusted
                } else {
                    DataTrustTier::ControlledCloud
                });
            let pii_redacted = match persisted.pii_redaction_mode {
                PiiRedactionMode::Always => true,
                PiiRedactionMode::Never => false,
                PiiRedactionMode::Auto => !is_local_or_lan,
            };
            connections.push(ConnectionBoundaryItem {
                id,
                display_name,
                endpoint,
                is_local_or_lan,
                trust_tier,
                pii_redacted,
            });
        }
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
            let kind = rec.str_or(&["kind"], "http").to_string();
            let raw_privacy = rec.str_or(&["privacy"], "local-only");
            let privacy = normalize_data_source_privacy(raw_privacy)
                .unwrap_or("local-only")
                .to_string();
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

    SecurityPolicySnapshot {
        schema_version: SECURITY_POLICY_SCHEMA_VERSION,
        data_boundary: DataBoundaryPolicy {
            pii_redaction_mode: persisted.pii_redaction_mode,
            auto_recall_memory_default,
            retrieval_default,
            connection_trust_tiers: persisted.connection_trust_tiers,
            connections,
            data_sources,
        },
        tool_policy: ToolPolicySection {
            default_permission_profile,
            enable_local_dev_tools,
            domain_policies: persisted.domain_policies,
            default_workspace_dir,
            allowed_dirs,
            shared_root_dirs,
        },
        saved_rules: SavedRulesSection {
            permission_rules,
            bash_prefixes,
        },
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

    let retrieval_default = match data_boundary
        .and_then(|o| {
            o.get("retrieval_default")
                .or_else(|| o.get("retrieval_enabled"))
        })
        .or_else(|| {
            root.get("retrieval_default")
                .or_else(|| root.get("retrieval_enabled"))
        }) {
        Some(Value::Bool(enabled)) => Some(json!({"enabled": *enabled})),
        Some(v) if v.is_object() => Some(v.clone()),
        Some(_) => {
            return Err((
                "invalid_argument",
                "retrieval_default must be a JSON object or boolean".to_string(),
            ));
        }
        None => None,
    };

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
            let canonical =
                normalize_data_source_privacy(s).map_err(|e| ("invalid_argument", e))?;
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
            let canonical_domain = match domain.as_str() {
                "files" => "files",
                "shell" => "shell",
                "network" => "network",
                "mcp" => "mcp",
                "browser_desktop" => "browser_desktop",
                "external_agents" => "external_agents",
                other => {
                    return Err((
                        "invalid_argument",
                        format!("unknown tool domain '{other}'"),
                    ));
                }
            };
            domain_patch_fields.push((canonical_domain, decision));
        }
    }

    let default_workspace_dir = tool_policy
        .and_then(|o| o.get("default_workspace_dir"))
        .or_else(|| root.get("default_workspace_dir"))
        .map(|v| {
            v.as_str().map(ToString::to_string).ok_or_else(|| {
                (
                    "invalid_argument",
                    "default_workspace_dir must be a string".to_string(),
                )
            })
        })
        .transpose()?;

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

    let allowed_dirs = tool_policy
        .and_then(|o| o.get("allowed_dirs"))
        .or_else(|| root.get("allowed_dirs"))
        .map(|v| parse_str_list(v, "allowed_dirs"))
        .transpose()?;

    let shared_root_dirs = tool_policy
        .and_then(|o| o.get("shared_root_dirs"))
        .or_else(|| root.get("shared_root_dirs"))
        .map(|v| parse_str_list(v, "shared_root_dirs"))
        .transpose()?;

    let bash_prefixes = saved_rules
        .and_then(|o| o.get("bash_prefixes"))
        .or_else(|| root.get("bash_prefixes"))
        .map(|v| parse_str_list(v, "bash_prefixes"))
        .transpose()?;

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
                persisted.explicit_domains.insert((*domain).to_string());
                match *domain {
                    "files" => persisted.domain_policies.files = *decision,
                    "shell" => persisted.domain_policies.shell = *decision,
                    "network" => persisted.domain_policies.network = *decision,
                    "mcp" => persisted.domain_policies.mcp = *decision,
                    "browser_desktop" => persisted.domain_policies.browser_desktop = *decision,
                    "external_agents" => persisted.domain_policies.external_agents = *decision,
                    _ => {}
                }
            }

            tx.set_kv(KV_SECURITY_POLICY, &serde_json::to_value(&persisted)?)?;

            // Sync `assistant_memory_default` AND `agent_settings.auto_recall_memory` together.
            if let Some(enabled) = auto_recall_memory_default {
                tx.set_kv("assistant_memory_default", &json!({"enabled": enabled}))?;
            }

            if let Some(ref ret) = retrieval_default {
                tx.set_kv("assistant_retrieval_default", ret)?;
            }

            let needs_settings_sync = default_permission_profile.is_some()
                || enable_local_dev_tools.is_some()
                || auto_recall_memory_default.is_some()
                || default_workspace_dir.is_some()
                || allowed_dirs.is_some()
                || shared_root_dirs.is_some()
                || bash_prefixes.is_some();

            if needs_settings_sync {
                let mut settings = tx.get_kv("agent_settings")?.unwrap_or_else(|| json!({}));
                if !settings.is_object() {
                    settings = json!({});
                }
                if let Some(obj) = settings.as_object_mut() {
                    if let Some(prof) = default_permission_profile {
                        obj.insert(
                            "permission_profile".into(),
                            json!(prof.as_canonical_str()),
                        );
                    }
                    if let Some(en) = enable_local_dev_tools {
                        obj.insert("enable_local_dev_tools".into(), json!(en));
                    }
                    if let Some(recall) = auto_recall_memory_default {
                        obj.insert("auto_recall_memory".into(), json!(recall));
                    }
                    if let Some(ref ws) = default_workspace_dir {
                        obj.insert("default_workspace_dir".into(), json!(ws));
                    }
                    if let Some(ref dirs) = allowed_dirs {
                        obj.insert("allowed_dirs".into(), json!(dirs));
                    }
                    if let Some(ref roots) = shared_root_dirs {
                        obj.insert("shared_root_dirs".into(), json!(roots));
                    }
                    if let Some(ref prefixes) = bash_prefixes {
                        obj.insert("bash_prefixes".into(), json!(prefixes));
                    }
                }
                tx.set_kv("agent_settings", &settings)?;
            }

            Ok(())
        })
        .map_err(|e| ("storage_error", e.to_string()))?;

    if let Some(mode) = final_pii_mode {
        set_pii_redaction_mode_override(mode.to_llm_override());
    }

    // Update per-data-source privacy fields outside the KV tx using module record helpers.
    for (ds_id, privacy) in data_source_privacy_patch {
        if let Ok(Some(mut rec)) = store.get_module_record::<Value>("data_source", &ds_id) {
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("privacy".into(), json!(privacy));
                obj.insert("updated_at_ms".into(), json!(now_ms()));
                let next_rev = obj.i64_any(&["revision"]).unwrap_or(1).max(1) + 1;
                obj.insert("revision".into(), json!(next_rev));
            }
            store
                .put_module_record("data_source", &ds_id, &rec)
                .map_err(|e| ("storage_error", e.to_string()))?;
        }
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

const CANONICAL_AUTOMATION_DOMAINS: &[&str] = &[
    "files",
    "shell",
    "network",
    "mcp",
    "browser_desktop",
];

fn domain_tool_pattern(domain: &str) -> Option<&'static str> {
    match domain {
        "files" => Some("write_file"),
        "shell" => Some("bash"),
        "network" => Some("web_fetch"),
        "mcp" => Some("mcp__*"),
        "browser_desktop" => Some("browser"),
        _ => None,
    }
}

pub fn automation_domain_tool_patterns(domain: &str) -> &'static [&'static str] {
    match domain {
        "files" => crate::turn_context::FILES_DOMAIN_TOOL_PATTERNS,
        "shell" => crate::turn_context::SHELL_DOMAIN_TOOL_PATTERNS,
        "network" => crate::turn_context::NETWORK_DOMAIN_TOOL_PATTERNS,
        "mcp" => crate::turn_context::MCP_DOMAIN_TOOL_PATTERNS,
        "browser_desktop" => crate::turn_context::BROWSER_DESKTOP_DOMAIN_TOOL_PATTERNS,
        _ => &[],
    }
}

fn automation_is_authorized(automation: &Value) -> bool {
    let format = automation
        .str_or(&["format"], "agent")
        .trim()
        .to_ascii_lowercase();
    if format == "script" {
        match automation.bool_any(&["authorizationApproved", "authorization_approved"]) {
            Some(v) => v,
            None => automation.bool_any(&["scriptApproved", "script_approved"]) == Some(true),
        }
    } else {
        automation
            .bool_any(&["authorizationApproved", "authorization_approved"])
            .unwrap_or(true)
    }
}

fn automation_declared_capabilities(automation: &Value) -> Vec<String> {
    if let Some(arr) = automation
        .get("approvedCapabilities")
        .or_else(|| automation.get("approved_capabilities"))
        .and_then(Value::as_array)
    {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for item in arr {
            if let Some(raw_dom) = item.as_str() {
                if let Some(canon) = crate::web_api::canonical_automation_capability_domain(raw_dom) {
                    if seen.insert(canon) {
                        out.push(canon.to_string());
                    }
                }
            }
        }
        return out;
    }
    let format = automation
        .str_or(&["format"], "agent")
        .trim()
        .to_ascii_lowercase();
    crate::web_api::default_automation_capabilities(&format)
        .into_iter()
        .map(ToString::to_string)
        .collect()
}

fn delete_automation_grant_records(store: &Store, automation_id: &str) {
    let prefix = format!("automation_grant:{automation_id}:");
    if let Ok(records) = store.list_module_records::<Value>("permission_grant") {
        for rec in records {
            let Some(rec_id) = rec
                .str_non_empty(&["id", "grant_id"])
                .map(ToString::to_string)
            else {
                continue;
            };
            if rec_id.starts_with(&prefix) {
                let _ = store.delete_module_record("permission_grant", &rec_id);
            }
        }
    }
}

/// Synchronize durable `module_records("permission_grant")` entries for a scheduled automation
/// so creation-time and edit-time capability approvals appear in `GET /api/security/policy`
/// and can be individually revoked via `revoke_permission_rule`.
pub fn sync_automation_permission_grants(store: &Store, automation: &Value) {
    let Some(id) = automation.str_non_empty(&["id"]) else {
        return;
    };
    delete_automation_grant_records(store, id);
    let _ = store.set_kv(&format!("automation_grants_synced:{id}"), &json!(true));
    if !automation_is_authorized(automation) {
        clear_hub_session_grants(store, &[format!("automation:{id}")], false);
        return;
    }
    let caps = automation_declared_capabilities(automation);
    let name = automation.str_non_empty(&["name", "title"]).unwrap_or(id);
    let resource_pattern = automation
        .pointer("/executionSpec/spec/execution_scope/root")
        .or_else(|| automation.pointer("/execution_spec/spec/execution_scope/root"))
        .and_then(Value::as_str)
        .or_else(|| automation.str_any(&["scriptCwd", "cwd"]))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("*");
    let conv_id = format!("automation:{id}");
    let ts = now_ms();
    for domain in caps {
        let Some(cap_pat) = domain_tool_pattern(&domain) else {
            continue;
        };
        let grant_id = format!("automation_grant:{id}:{domain}");
        let grant = json!({
            "id": grant_id,
            "grant_id": grant_id,
            "target": {
                "type": "conversation",
                "conversation_id": conv_id,
            },
            "session_id": conv_id,
            "conversation_id": conv_id,
            "automation_id": id,
            "automation_name": name,
            "domain": domain,
            "capability_pattern": cap_pat,
            "tool_pattern": cap_pat,
            "resource_pattern": resource_pattern,
            "decision": "allow",
            "action": "allow",
            "source": "automation_creation",
            "active": true,
            "created_at_ms": ts,
            "updated_at_ms": ts,
        });
        let _ = store.put_module_record("permission_grant", &grant_id, &grant);
    }
}

/// Remove all durable `automation_grant:{automation_id}:*` records when an automation is deleted.
pub fn revoke_automation_permission_grants(store: &Store, automation_id: &str) {
    let trimmed = automation_id.trim();
    if trimmed.is_empty() {
        return;
    }
    delete_automation_grant_records(store, trimmed);
    let _ = store.delete_kv(&format!("automation_grants_synced:{trimmed}"));
    clear_hub_session_grants(store, &[format!("automation:{trimmed}")], false);
}

/// Read live `automation_grant:{automation_id}:*` records from `store` to compute the currently
/// active authorized capability domains for an automation. Falls back to
/// `automation["approvedCapabilities"]` only if no grants were ever persisted for a legacy
/// record; returns empty if explicitly revoked or unauthorized.
pub fn active_automation_approved_capabilities(
    store: &Store,
    automation_id: &str,
    automation: &Value,
) -> Vec<String> {
    if !automation_is_authorized(automation) {
        return Vec::new();
    }
    let prefix = format!("automation_grant:{automation_id}:");
    let mut live: HashSet<&'static str> = HashSet::new();
    if let Ok(records) = store.list_module_records::<Value>("permission_grant") {
        for rec in records {
            if rec.bool_any(&["active"]) == Some(false)
                || rec.get("deleted_at_ms").is_some_and(|v| !v.is_null())
            {
                continue;
            }
            let Some(rec_id) = rec.str_non_empty(&["id", "grant_id"]) else {
                continue;
            };
            if !rec_id.starts_with(&prefix) {
                continue;
            }
            let raw_dom = rec
                .str_non_empty(&["domain"])
                .unwrap_or_else(|| rec_id.trim_start_matches(&prefix));
            if let Some(canon) = crate::web_api::canonical_automation_capability_domain(raw_dom) {
                live.insert(canon);
            }
        }
    }
    if !live.is_empty() {
        return CANONICAL_AUTOMATION_DOMAINS
            .iter()
            .filter(|dom| live.contains(**dom))
            .map(|dom| (*dom).to_string())
            .collect();
    }
    let ever_synced = store
        .get_kv(&format!("automation_grants_synced:{automation_id}"))
        .ok()
        .flatten()
        .is_some();
    if ever_synced {
        return Vec::new();
    }
    automation_declared_capabilities(automation)
}

/// Inject `RuleScope::User` `Allow` rules for each still-active authorized domain of an
/// automation into `policy` so scheduled/manual executions honor creation-time approvals
/// while global `SecurityPolicy` `CliOverride` `Deny` rules still take precedence.
pub fn apply_automation_capability_grants(
    store: &Store,
    automation_id: &str,
    automation: &Value,
    policy: &mut EffectivePolicy,
) -> Vec<String> {
    let active_caps = active_automation_approved_capabilities(store, automation_id, automation);
    for domain in &active_caps {
        for &tool_pat in automation_domain_tool_patterns(domain) {
            let rule = PermissionRule {
                scope: RuleScope::User,
                action: PermissionAction::Allow,
                tool_pattern: tool_pat.to_string(),
                resource_pattern: None,
            };
            if !policy.rules.contains(&rule) {
                policy.rules.push(rule);
            }
        }
    }
    active_caps
}
