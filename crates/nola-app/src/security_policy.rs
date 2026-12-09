// SPDX-License-Identifier: Apache-2.0
//! Unified SecurityPolicy single source of truth (`schema_version = 1`) persisted in SQLite KV
//! (`security_policy_v1`) and synchronized with `agent_settings`, `assistant_memory_default`,
//! `assistant_retrieval_default`, `permission_rules`, `data_source` records, and runtime PII redaction.

use std::collections::BTreeMap;

use nola_llm::{set_pii_redaction_mode_override, PiiRedactionModeOverride};
use nola_store::Store;
use nola_types::{now_ms, PermissionProfile};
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

    let permission_rules = parse_saved_permission_rules(store.get_kv("permission_rules").ok().flatten());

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

/// Revoke a single saved permission rule by ID, or clear all saved permission rules when `rule_id` is `None`.
pub fn revoke_permission_rule(
    store: &Store,
    rule_id: Option<&str>,
) -> Result<SecurityPolicySnapshot, (&'static str, String)> {
    let target = rule_id.map(str::trim).filter(|s| !s.is_empty());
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
                    if stored_id == Some(target_id) {
                        return false;
                    }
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
                    synth != target_id
                });
                tx.set_kv("permission_rules", &updated)?;
            }
            Ok(())
        })
        .map_err(|e| ("storage_error", e.to_string()))?;

    let cfg = load_active_config(store);
    Ok(load_security_policy(store, &cfg))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppliedConfig, ConnectionConfig, LlmSection};
    use nola_llm::{pii_redaction_mode_override, should_redact_pii};
    use std::sync::Mutex;

    static PII_TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn security_policy_load_patch_validation_and_dual_memory_sync() {
        let _guard = PII_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        set_pii_redaction_mode_override(PiiRedactionModeOverride::Auto);

        let store = Store::open_in_memory().unwrap();
        let mut cfg = AppliedConfig::default();
        cfg.llm = LlmSection {
            default_model: None,
            connections: vec![
                ConnectionConfig {
                    id: "local-ollama".into(),
                    endpoint: "http://127.0.0.1:11434/v1".into(),
                    protocol: None,
                    provider: None,
                    api_key: None,
                    api_key_env: None,
                    models: vec![],
                },
                ConnectionConfig {
                    id: "cloud-openai".into(),
                    endpoint: "https://api.openai.com/v1".into(),
                    protocol: None,
                    provider: None,
                    api_key: None,
                    api_key_env: None,
                    models: vec![],
                },
            ],
        };
        crate::config::save_applied_config(&store, &cfg).unwrap();

        store
            .put_module_record(
                "data_source",
                "ds-notes",
                &json!({
                    "id": "ds-notes",
                    "name": "Local Notes",
                    "kind": "file",
                    "privacy": "local-only",
                    "default_enabled": true,
                    "revision": 1
                }),
            )
            .unwrap();

        let snap = load_security_policy(&store, &cfg);
        assert_eq!(snap.schema_version, 1);
        assert_eq!(snap.data_boundary.pii_redaction_mode, PiiRedactionMode::Auto);
        assert!(snap.data_boundary.auto_recall_memory_default);
        assert_eq!(snap.tool_policy.domain_policies.network, ToolDomainDecision::Allow);
        assert_eq!(snap.tool_policy.domain_policies.shell, ToolDomainDecision::Ask);
        assert_eq!(snap.tool_policy.domain_policies.external_agents, ToolDomainDecision::Allow);
        assert_eq!(snap.data_boundary.connections.len(), 2);
        assert_eq!(snap.data_boundary.connections[0].trust_tier, DataTrustTier::LocalTrusted);
        assert!(!snap.data_boundary.connections[0].pii_redacted);
        assert_eq!(snap.data_boundary.connections[1].trust_tier, DataTrustTier::ControlledCloud);
        assert!(snap.data_boundary.connections[1].pii_redacted);
        assert_eq!(snap.data_boundary.data_sources.len(), 1);
        assert_eq!(snap.data_boundary.data_sources[0].privacy, "local-only");

        // Strict validation: invalid permission_profile or enum MUST fail WITHOUT mutating anything!
        let bad = patch_security_policy(
            &store,
            &json!({
                "data_boundary": { "auto_recall_memory_default": false },
                "tool_policy": { "default_permission_profile": "invalid_profile_xyz" }
            }),
        );
        assert!(bad.is_err());
        let after_bad = load_security_policy(&store, &cfg);
        assert!(
            after_bad.data_boundary.auto_recall_memory_default,
            "invalid patch must not partially mutate state"
        );

        // Valid patch: syncs dual memory keys, PII runtime override, domain policies, and data source privacy.
        let updated = patch_security_policy(
            &store,
            &json!({
                "data_boundary": {
                    "pii_redaction_mode": "always",
                    "auto_recall_memory_default": false,
                    "connection_trust_tiers": { "cloud-openai": "strict_isolated" },
                    "data_source_privacy": { "ds-notes": "allow-cloud-context" }
                },
                "tool_policy": {
                    "default_permission_profile": "allow_all",
                    "enable_local_dev_tools": false,
                    "domain_policies": {
                        "network": "deny",
                        "external_agents": "deny"
                    }
                }
            }),
        )
        .unwrap();

        assert_eq!(updated.data_boundary.pii_redaction_mode, PiiRedactionMode::Always);
        assert_eq!(pii_redaction_mode_override(), PiiRedactionModeOverride::Always);
        assert!(should_redact_pii("http://127.0.0.1:11434/v1"));
        assert!(!updated.data_boundary.auto_recall_memory_default);
        assert_eq!(updated.tool_policy.default_permission_profile, "allow_all");
        assert!(!updated.tool_policy.enable_local_dev_tools);
        assert_eq!(updated.tool_policy.domain_policies.network, ToolDomainDecision::Deny);
        assert_eq!(updated.tool_policy.domain_policies.external_agents, ToolDomainDecision::Deny);
        assert_eq!(
            updated.data_boundary.connection_trust_tiers.get("cloud-openai"),
            Some(&DataTrustTier::StrictIsolated)
        );
        assert_eq!(updated.data_boundary.data_sources[0].privacy, "allow-cloud-context");

        // Verify BOTH KV keys were synced for auto_recall_memory_default.
        let mem_kv = store.get_kv("assistant_memory_default").unwrap().unwrap();
        assert_eq!(mem_kv["enabled"], json!(false));
        let settings_kv = store.get_kv("agent_settings").unwrap().unwrap();
        assert_eq!(settings_kv["auto_recall_memory"], json!(false));
        assert_eq!(settings_kv["permission_profile"], json!("allow_all"));

        // Reset global override so other tests see Auto.
        set_pii_redaction_mode_override(PiiRedactionModeOverride::Auto);
    }

    #[test]
    fn security_policy_revoke_single_and_all_rules() {
        let store = Store::open_in_memory().unwrap();
        store
            .set_kv(
                "permission_rules",
                &json!([
                    {
                        "action": "allow",
                        "tool_pattern": "bash",
                        "resource_pattern": "bash_prefix:git status",
                        "enabled": true,
                        "source": "allow_always"
                    },
                    {
                        "id": "custom-rule-2",
                        "action": "allow",
                        "tool_pattern": "read_file",
                        "resource_pattern": "exact:/tmp/a.txt",
                        "enabled": true
                    }
                ]),
            )
            .unwrap();

        let cfg = AppliedConfig::default();
        let snap = load_security_policy(&store, &cfg);
        assert_eq!(snap.saved_rules.permission_rules.len(), 2);
        let first_id = snap.saved_rules.permission_rules[0].id.clone();
        assert!(first_id.starts_with("rule:"));
        assert_eq!(snap.saved_rules.permission_rules[1].id, "custom-rule-2");

        // Revoke single rule by synthetic ID
        let after_one = revoke_permission_rule(&store, Some(&first_id)).unwrap();
        assert_eq!(after_one.saved_rules.permission_rules.len(), 1);
        assert_eq!(after_one.saved_rules.permission_rules[0].id, "custom-rule-2");

        // Revoke all remaining rules
        let after_all = revoke_permission_rule(&store, None).unwrap();
        assert!(after_all.saved_rules.permission_rules.is_empty());
    }

    #[test]
    fn network_domain_policy_denies_effective_policy_network_allowed_and_chatgpt_names_are_clean() {
        let store = Store::open_in_memory().unwrap();
        let cfg = AppliedConfig::default();

        // Default network domain is Allow
        let initial = load_security_policy(&store, &cfg);
        assert_eq!(initial.tool_policy.domain_policies.network, ToolDomainDecision::Allow);

        // Patch network domain to Deny
        let denied = patch_security_policy(
            &store,
            &json!({"tool_policy": {"domain_policies": {"network": "deny"}}}),
        )
        .unwrap();
        assert_eq!(denied.tool_policy.domain_policies.network, ToolDomainDecision::Deny);

        let network_allowed = denied.tool_policy.domain_policies.network != ToolDomainDecision::Deny
            && !cfg
                .network_policy
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case("deny"));
        assert!(!network_allowed);
        let eff = nola_engine::EffectivePolicy::load(
            std::path::Path::new("."),
            None,
            false,
            Some(PermissionProfile::WorkspaceAuto),
            network_allowed,
        );
        assert!(!eff.network_allowed);

        // Verify SIWC default snapshot and connection name normalization have no redundant suffix
        let siwc_snap = crate::cli::model_siwc::siwc_default_connection_snapshot("acc-1", 1);
        assert_eq!(siwc_snap["document"]["connection"]["display_name"], "ChatGPT");
        assert_eq!(
            crate::daemon::domain::normalize_chatgpt_connection_name(
                "ChatGPT (Sign in with ChatGPT)"
            ),
            "ChatGPT"
        );
        let legacy_conn = json!({
            "id": "siwc-acc-1",
            "display_name": "ChatGPT (Sign in with ChatGPT)",
            "revision": 2
        });
        let normalized_snap = crate::daemon::domain::build_connection_snapshot(&legacy_conn);
        assert_eq!(normalized_snap["document"]["connection"]["display_name"], "ChatGPT");
    }

    #[test]
    fn security_policy_patch_accepts_canonical_and_alias_toggle_keys() {
        let store = Store::open_in_memory().unwrap();
        let cfg = AppliedConfig::default();

        // Legacy/alias top-level keys (sent by macOS Permissions & Data UI) MUST NOT be silently dropped.
        let after_aliases = patch_security_policy(
            &store,
            &json!({
                "memory_auto_recall": false,
                "retrieval_enabled": false,
                "local_dev_tools_enabled": false
            }),
        )
        .unwrap();
        assert!(!after_aliases.data_boundary.auto_recall_memory_default);
        assert_eq!(after_aliases.data_boundary.retrieval_default, json!({"enabled": false}));
        assert!(!after_aliases.tool_policy.enable_local_dev_tools);

        // Verify persisted KV mirrors are synced as well.
        assert_eq!(
            store.get_kv("assistant_memory_default").unwrap().unwrap()["enabled"],
            json!(false)
        );
        assert_eq!(
            store.get_kv("assistant_retrieval_default").unwrap().unwrap(),
            json!({"enabled": false})
        );
        let settings = store.get_kv("agent_settings").unwrap().unwrap();
        assert_eq!(settings["auto_recall_memory"], json!(false));
        assert_eq!(settings["enable_local_dev_tools"], json!(false));

        // Nested alias keys inside data_boundary / tool_policy also work.
        let after_nested_aliases = patch_security_policy(
            &store,
            &json!({
                "data_boundary": {
                    "memory_auto_recall": true,
                    "retrieval_enabled": true
                },
                "tool_policy": {
                    "local_dev_tools_enabled": true
                }
            }),
        )
        .unwrap();
        assert!(after_nested_aliases.data_boundary.auto_recall_memory_default);
        assert_eq!(
            after_nested_aliases.data_boundary.retrieval_default,
            json!({"enabled": true})
        );
        assert!(after_nested_aliases.tool_policy.enable_local_dev_tools);

        // Canonical keys continue to work and override object retrieval_default.
        let after_canonical = patch_security_policy(
            &store,
            &json!({
                "data_boundary": {
                    "auto_recall_memory_default": false,
                    "retrieval_default": {"mode": "manual", "enabled": false}
                },
                "tool_policy": {
                    "enable_local_dev_tools": false
                }
            }),
        )
        .unwrap();
        assert!(!after_canonical.data_boundary.auto_recall_memory_default);
        assert_eq!(
            after_canonical.data_boundary.retrieval_default,
            json!({"mode": "manual", "enabled": false})
        );
        assert!(!after_canonical.tool_policy.enable_local_dev_tools);

        // Invalid retrieval_enabled type fails strictly without mutating state.
        let bad = patch_security_policy(
            &store,
            &json!({
                "memory_auto_recall": true,
                "retrieval_enabled": "not-a-bool-or-object"
            }),
        );
        assert!(bad.is_err());
        let reloaded = load_security_policy(&store, &cfg);
        assert!(!reloaded.data_boundary.auto_recall_memory_default);
    }
}
