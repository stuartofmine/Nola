// SPDX-License-Identifier: Apache-2.0
//! Configuration loader, Vault-backed secret persistence, layered config discovery,
//! schema validation, and route resolver supporting Nola JSON/JSONC configs
//! (including Harbor/Terminal-Bench `model apply-config` payloads).

use crate::json_args::JsonValueExt;
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use nola_store::{Store, Vault};
use nola_types::{FrozenSystemBlock, ModelCapabilities, ModelProtocol, ModelRouteConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub use nola_modules::tool_policy::KV_APPLIED_CONFIG;
pub const KV_VAULT_PATH: &str = "nola_vault_path";
pub const MAX_CONFIG_FILE_BYTES: u64 = 1024 * 1024; // 1 MiB

/// Optional fallback route declaration accepted on `llm.fallbacks`, top-level `fallbacks`,
/// or per-connection `fallbacks`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FallbackRouteConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connection: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(
        default,
        alias = "base_url",
        alias = "baseURL",
        skip_serializing_if = "Option::is_none"
    )]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    #[serde(default, alias = "apiKey", skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    #[serde(default, alias = "apiKeyEnv", skip_serializing_if = "Option::is_none")]
    pub api_key_env: Option<String>,
    #[serde(
        default,
        alias = "credentialRef",
        skip_serializing_if = "Option::is_none"
    )]
    pub credential_ref: Option<String>,
}

/// Preserved extended metadata for a connection (`name`, `credential_ref`, `fallbacks`,
/// and per-model display `name`s) stored alongside `LlmSection` without changing
/// external struct literal layouts for `ConnectionConfig` / `ModelEntry`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionExtras {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        alias = "credentialRef",
        skip_serializing_if = "Option::is_none"
    )]
    pub credential_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<FallbackRouteConfig>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub model_names: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppliedConfig {
    #[serde(default)]
    pub llm: LlmSection,
    #[serde(default)]
    pub network_policy: Option<String>,
    #[serde(default)]
    pub max_iterations: Option<usize>,
    #[serde(default)]
    pub instructions: Vec<String>,
    #[serde(default)]
    pub model_capabilities: Option<Value>,
    // Runtime overlay only. Saving config must never turn a manual override into a provider default.
    #[serde(skip)]
    pub capability_overrides: BTreeMap<String, BTreeMap<String, Value>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub connection_extras: BTreeMap<String, ConnectionExtras>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallbacks: Vec<FallbackRouteConfig>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LlmSection {
    #[serde(default)]
    pub default_model: Option<DefaultModelSelection>,
    #[serde(default)]
    pub connections: Vec<ConnectionConfig>,
}

/// Alias for callers referencing `LlmConfig`.
pub type LlmConfig = LlmSection;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DefaultModelSelection {
    pub connection: String,
    pub model: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ConnectionConfig {
    pub id: String,
    pub endpoint: String,
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub models: Vec<ModelEntry>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ModelEntry {
    pub id: String,
    #[serde(default)]
    pub context_window: Option<usize>,
    #[serde(
        default,
        alias = "auto_compact_threshold_tokens",
        alias = "compactThresholdTokens",
        skip_serializing_if = "Option::is_none"
    )]
    pub compact_threshold_tokens: Option<usize>,
    #[serde(default)]
    pub max_output_tokens: Option<usize>,
    #[serde(default)]
    pub temperature: Option<f64>,
    #[serde(default)]
    pub top_p: Option<f64>,
    #[serde(default, alias = "topK", skip_serializing_if = "Option::is_none")]
    pub top_k: Option<u32>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub capabilities: Option<ModelCapabilities>,
}

fn resolve_home_dir_from_lookup<F>(lookup: F) -> PathBuf
where
    F: Fn(&str) -> Option<String>,
{
    for key in ["NOLA_HOME", "HOME", "USERPROFILE"] {
        if let Some(val) = lookup(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
    }
    PathBuf::from(".")
}

pub fn default_home_dir() -> PathBuf {
    resolve_home_dir_from_lookup(|k| std::env::var(k).ok())
}

pub fn default_db_path() -> PathBuf {
    if let Ok(explicit) = std::env::var("NOLA_DB_PATH") {
        if !explicit.trim().is_empty() {
            return PathBuf::from(explicit);
        }
    }
    default_home_dir().join(".nola/nola-v2.db")
}

pub fn default_vault_path(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("vault.json")
}

pub(crate) fn vault_secret_key(conn_id: &str) -> String {
    format!("model_conn_key:{conn_id}")
}

pub(crate) fn resolve_vault_path_for_store(store: &Store) -> PathBuf {
    if let Ok(Some(val)) = store.get_kv(KV_VAULT_PATH) {
        if let Some(p) = val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return PathBuf::from(p);
        }
    }
    if let Ok(explicit) = std::env::var("NOLA_VAULT_PATH") {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    default_vault_path(&default_db_path())
}

pub(crate) fn open_vault_for_store(store: &Store) -> Result<Vault, String> {
    let vault_path = resolve_vault_path_for_store(store);
    Vault::open(vault_path).map_err(|e| format!("failed to open secret vault: {e}"))
}

/// Bind an explicit Vault file path to `store` (useful for isolated tests or custom DB dirs).
pub fn bind_store_vault_path(store: &Store, vault_path: &Path) -> Result<(), String> {
    store
        .set_kv(KV_VAULT_PATH, &json!(vault_path.display().to_string()))
        .map_err(|e| e.to_string())
}

/// Strip JSONC `//` line comments, `/* ... */` block comments, and trailing commas
/// outside of string literals so standard `serde_json` parses both JSON and JSONC cleanly.
pub fn strip_jsonc(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut no_comments = String::with_capacity(input.len());
    let mut i = 0;
    let mut in_str = false;
    let mut escaped = false;
    while i < bytes.len() {
        let ch = bytes[i];
        if in_str {
            if ch < 0x80 {
                no_comments.push(ch as char);
                if escaped {
                    escaped = false;
                } else if ch == b'\\' {
                    escaped = true;
                } else if ch == b'"' {
                    in_str = false;
                }
                i += 1;
            } else if let Some(c) = input[i..].chars().next() {
                no_comments.push(c);
                escaped = false;
                i += c.len_utf8();
            } else {
                break;
            }
            continue;
        }
        if ch == b'"' {
            in_str = true;
            no_comments.push('"');
            i += 1;
            continue;
        }
        if ch == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if ch == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                if bytes[i] == b'\n' {
                    no_comments.push('\n');
                }
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if ch < 0x80 {
            no_comments.push(ch as char);
            i += 1;
        } else {
            let rest = &input[i..];
            if let Some(c) = rest.chars().next() {
                no_comments.push(c);
                i += c.len_utf8();
            } else {
                break;
            }
        }
    }

    // Remove trailing commas before `}` or `]` outside strings
    let nb = no_comments.as_bytes();
    let mut out = String::with_capacity(no_comments.len());
    let mut j = 0;
    in_str = false;
    escaped = false;
    while j < nb.len() {
        let ch = nb[j];
        if in_str {
            if ch < 0x80 {
                out.push(ch as char);
                if escaped {
                    escaped = false;
                } else if ch == b'\\' {
                    escaped = true;
                } else if ch == b'"' {
                    in_str = false;
                }
                j += 1;
            } else if let Some(c) = no_comments[j..].chars().next() {
                out.push(c);
                escaped = false;
                j += c.len_utf8();
            } else {
                break;
            }
            continue;
        }
        if ch == b'"' {
            in_str = true;
            out.push('"');
            j += 1;
            continue;
        }
        if ch == b',' {
            let mut k = j + 1;
            while k < nb.len() && matches!(nb[k], b' ' | b'\t' | b'\r' | b'\n') {
                k += 1;
            }
            if k < nb.len() && matches!(nb[k], b'}' | b']') {
                j += 1;
                continue;
            }
        }
        if ch < 0x80 {
            out.push(ch as char);
            j += 1;
        } else if let Some(c) = no_comments[j..].chars().next() {
            out.push(c);
            j += c.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Discover the highest-priority config file path using layered resolution:
/// 1. Walk upward from `cwd` to the git root (inclusive), checking `.nola/config.jsonc` then `.nola/config.json`.
/// 2. Fall back to `$HOME/.nola/config.jsonc` then `$HOME/.nola/config.json`.
pub fn discover_config_path(cwd: &Path) -> Option<PathBuf> {
    let mut dir = Some(cwd);
    while let Some(cur) = dir {
        for rel in [".nola/config.jsonc", ".nola/config.json"] {
            let cand = cur.join(rel);
            if fs::symlink_metadata(&cand).is_ok() {
                return Some(cand);
            }
        }
        if cur.join(".git").exists() {
            break;
        }
        dir = cur.parent();
    }

    let home = default_home_dir();
    for rel in [".nola/config.jsonc", ".nola/config.json"] {
        let cand = home.join(rel);
        if fs::symlink_metadata(&cand).is_ok() {
            return Some(cand);
        }
    }
    None
}

/// Read a config file safely: rejects symlinks and enforces a strict 1 MiB file size cap.
pub fn read_config_file_safe(path: &Path) -> Result<String, String> {
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("failed to inspect config {}: {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "refusing to load symlinked config file: {}",
            path.display()
        ));
    }
    if !meta.file_type().is_file() {
        return Err(format!(
            "config path is not a regular file: {}",
            path.display()
        ));
    }
    if meta.len() > MAX_CONFIG_FILE_BYTES {
        return Err(format!(
            "config file {} exceeds {} byte size limit",
            path.display(),
            MAX_CONFIG_FILE_BYTES
        ));
    }
    let f = fs::File::open(path)
        .map_err(|e| format!("failed to open config {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    f.take(MAX_CONFIG_FILE_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read config {}: {e}", path.display()))?;
    if buf.len() as u64 > MAX_CONFIG_FILE_BYTES {
        return Err(format!(
            "config file {} exceeds {} byte size limit",
            path.display(),
            MAX_CONFIG_FILE_BYTES
        ));
    }
    String::from_utf8(buf)
        .map_err(|e| format!("config file {} is not valid UTF-8: {e}", path.display()))
}

/// Validate `AppliedConfig` invariants:
/// - No empty or duplicate connection IDs
/// - No empty or duplicate model IDs within a connection
/// - `default_model`, if set, must reference an existing connection (and an existing model when models are declared).
pub fn validate_config(cfg: &AppliedConfig) -> Result<(), String> {
    let mut seen_conns: HashSet<&str> = HashSet::new();
    for conn in &cfg.llm.connections {
        let cid = conn.id.trim();
        if cid.is_empty() {
            return Err("connection id must not be empty".into());
        }
        if !seen_conns.insert(cid) {
            return Err(format!("duplicate connection id '{cid}'"));
        }
        let mut seen_models: HashSet<&str> = HashSet::new();
        for model in &conn.models {
            let mid = model.id.trim();
            if mid.is_empty() {
                return Err(format!("connection '{cid}' contains an empty model id"));
            }
            if !seen_models.insert(mid) {
                return Err(format!("duplicate model id '{mid}' in connection '{cid}'"));
            }
        }
    }

    if let Some(sel) = &cfg.llm.default_model {
        let sel_conn = sel.connection.trim();
        let sel_model = sel.model.trim();
        if sel_conn.is_empty() || sel_model.is_empty() {
            return Err("default_model requires non-empty 'connection' and 'model'".into());
        }
        let Some(conn) = cfg.llm.connections.iter().find(|c| c.id.trim() == sel_conn) else {
            return Err(format!(
                "default_model references unknown connection '{sel_conn}'"
            ));
        };
        if !conn.models.is_empty() && !conn.models.iter().any(|m| m.id.trim() == sel_model) {
            return Err(format!(
                "default_model references unknown model '{sel_model}' in connection '{sel_conn}'"
            ));
        }
    }
    Ok(())
}

fn parse_fallback_entry(val: &Value) -> Option<FallbackRouteConfig> {
    if let Some(s) = val.as_str() {
        let trimmed = s.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some((conn, model)) = trimmed.split_once('/') {
            return Some(FallbackRouteConfig {
                connection: Some(conn.trim().to_string()),
                model: Some(model.trim().to_string()),
                ..Default::default()
            });
        }
        return Some(FallbackRouteConfig {
            model: Some(trimmed.to_string()),
            ..Default::default()
        });
    }
    serde_json::from_value::<FallbackRouteConfig>(val.clone()).ok()
}

fn parse_fallback_array(val: Option<&Value>) -> Vec<FallbackRouteConfig> {
    val.and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(parse_fallback_entry).collect())
        .unwrap_or_default()
}

fn harvest_config_extras(raw: &Value, cfg: &mut AppliedConfig) {
    if let Some(conns) = raw.pointer("/llm/connections").and_then(|v| v.as_array()) {
        for c in conns {
            let Some(cid) = c.str_any(&["id"])
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let entry = cfg.connection_extras.entry(cid.to_string()).or_default();
            if let Some(name) = c.str_any(&["name", "display_name", "displayName"])
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.name = Some(name.to_string());
            }
            if let Some(cred_ref) = c.str_any(&["credential_ref", "credentialRef"])
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.credential_ref = Some(cred_ref.to_string());
            }
            let conn_fallbacks = parse_fallback_array(c.get("fallbacks"));
            if !conn_fallbacks.is_empty() {
                entry.fallbacks = conn_fallbacks;
            }
            if let Some(models) = c.arr_any(&["models"]) {
                for m in models {
                    let Some(mid) = m.str_any(&["id"])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if let Some(mname) = m.str_any(&["name", "display_name", "displayName"])
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        entry.model_names.insert(mid.to_string(), mname.to_string());
                    }
                }
            }
        }
    }

    let llm_fallbacks = parse_fallback_array(raw.pointer("/llm/fallbacks"));
    if !llm_fallbacks.is_empty() {
        cfg.fallbacks = llm_fallbacks;
    } else if cfg.fallbacks.is_empty() {
        let root_fallbacks = parse_fallback_array(raw.get("fallbacks"));
        if !root_fallbacks.is_empty() {
            cfg.fallbacks = root_fallbacks;
        }
    }

    // Prune completely empty ConnectionExtras entries so serialized kv stays lean.
    cfg.connection_extras.retain(|_, ex| {
        ex.name.is_some()
            || ex.credential_ref.is_some()
            || !ex.fallbacks.is_empty()
            || !ex.model_names.is_empty()
    });
}

/// Parse cleaned JSON (after `strip_jsonc`) into `AppliedConfig`, preserving connection/model
/// `name` fields, `credential_ref` / `credentialRef`, and optional `fallbacks` arrays.
pub fn parse_applied_config_json(clean_json: &str) -> Result<AppliedConfig, String> {
    let raw: Value = serde_json::from_str(clean_json)
        .map_err(|e| format!("failed to parse config JSON: {e}"))?;
    let mut cfg: AppliedConfig = serde_json::from_value(raw.clone())
        .map_err(|e| format!("failed to decode config schema: {e}"))?;
    harvest_config_extras(&raw, &mut cfg);
    Ok(cfg)
}

/// Save `AppliedConfig` into `store`, extracting every non-empty literal `api_key` into the
/// AES-256-GCM `Vault` under `model_conn_key:<conn.id>` and NEVER writing plaintext keys to SQLite `kv`.
pub fn save_applied_config(store: &Store, cfg: &AppliedConfig) -> Result<(), String> {
    let val = prepare_applied_config(store, cfg)?;
    store.set_kv(KV_APPLIED_CONFIG, &val).map_err(|e| e.to_string())
}

pub(crate) fn prepare_applied_config(store: &Store, cfg: &AppliedConfig) -> Result<Value, String> {
    prepare_config_with_vault(&open_vault_for_store(store)?, cfg)
}

pub(crate) fn prepare_config_with_vault(vault: &Vault, cfg: &AppliedConfig) -> Result<Value, String> {
    validate_config(cfg)?;
    let mut persisted = cfg.clone();

    for conn in &mut persisted.llm.connections {
        let key_name = vault_secret_key(&conn.id);
        let has_cred_ref = persisted
            .connection_extras
            .get(&conn.id)
            .and_then(|e| e.credential_ref.as_deref())
            .is_some_and(|s| !s.trim().is_empty());
        match conn.api_key.as_deref().map(str::trim) {
            Some(raw) if !raw.is_empty() && !raw.starts_with("env:") => {
                // Only write to `model_conn_key:<id>` when not backed purely by an external credential_ref
                // (or update vault key if inline key was explicitly provided).
                if !has_cred_ref {
                    vault.set_secret(&key_name, raw).map_err(|e| {
                        format!("failed to store API key for '{}' in vault: {e}", conn.id)
                    })?;
                }
                // Strip plaintext secret before writing to SQLite kv!
                conn.api_key = None;
            }
            Some(raw) if raw.starts_with("env:") => {
                // Keep `env:VAR_NAME` reference intact (not a secret).
            }
            _ => {
                if !has_cred_ref {
                    let _ = vault.delete_secret(&key_name);
                }
                conn.api_key = None;
            }
        }
    }

    for (idx, fb) in persisted.fallbacks.iter_mut().enumerate() {
        store_fallback_key(vault, fb, &format!("fallback_key:global:{idx}"))?;
    }
    for (cid, ex) in &mut persisted.connection_extras {
        for (idx, fb) in ex.fallbacks.iter_mut().enumerate() {
            store_fallback_key(vault, fb, &format!("fallback_key:connection:{cid}:{idx}"))?;
        }
    }

    serde_json::to_value(&persisted).map_err(|e| e.to_string())
}

fn store_fallback_key(vault: &Vault, fb: &mut FallbackRouteConfig, key: &str) -> Result<(), String> {
    if let Some(raw) = fb.api_key.as_deref().map(str::trim).filter(|v| !v.is_empty() && !v.starts_with("env:")) {
        vault.set_secret(key, raw).map_err(|e| e.to_string())?;
        fb.credential_ref = Some(key.to_owned());
        fb.api_key = None;
    }
    Ok(())
}

/// Apply a config file into `store` (supports JSON and JSONC, rejects symlinks & >1 MiB files,
/// validates config, preserves connection/model names, `credential_ref`, and `fallbacks`,
/// and stores API keys strictly in `Vault`).
pub fn apply_config_file(store: &Store, path: &Path) -> Result<AppliedConfig, String> {
    let raw = read_config_file_safe(path)?;
    let clean = strip_jsonc(&raw);
    let mut cfg = parse_applied_config_json(&clean)
        .map_err(|e| format!("failed to parse config JSON {}: {e}", path.display()))?;
    save_applied_config(store, &cfg)?;
    hydrate_runtime_config(store, &mut cfg);
    Ok(cfg)
}

fn lookup_vault_credential_ref(vault: &Vault, cred_ref: &str) -> Option<String> {
    let trimmed = cred_ref.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("env:") {
        return Some(trimmed.to_string());
    }
    if let Ok(Some(secret)) = vault.get_secret(trimmed) {
        if !secret.trim().is_empty() {
            return Some(secret);
        }
    }
    if let Ok(Some(secret)) = vault.get_secret(&format!("credential:{trimmed}")) {
        if !secret.trim().is_empty() {
            return Some(secret);
        }
    }
    None
}

/// Explicit credential references never inherit a previously saved connection key.
fn hydrate_runtime_config(store: &Store, cfg: &mut AppliedConfig) {
    for (id, rows) in store.model_assessments().unwrap_or_default() {
        for row in rows.as_array().into_iter().flatten() {
            let (Some(model), Some(protocol), Some(caps)) = (
                row["model_id"].as_str(), row["protocol"].as_str(), row.get("user_override").filter(|v| v.is_object())
            ) else { continue };
            let key = format!("{}:{model}", crate::model_catalog::wire_protocol(protocol));
            cfg.capability_overrides.entry(id.clone()).or_default()
                .insert(key, crate::model_catalog::normalize_execution_capabilities(Some(caps), model));
        }
    }

    let Ok(vault) = open_vault_for_store(store) else { return };
    for conn in &mut cfg.llm.connections {
        if conn.api_key.as_deref().is_some_and(|v| !v.trim().is_empty()) { continue; }
        conn.api_key = match cfg.connection_extras.get(&conn.id).and_then(|ex| ex.credential_ref.as_deref()) {
            Some(reference) => lookup_vault_credential_ref(&vault, reference),
            None => vault.get_secret(&vault_secret_key(&conn.id)).ok().flatten(),
        };
    }
    for fb in cfg.fallbacks.iter_mut().chain(cfg.connection_extras.values_mut().flat_map(|ex| &mut ex.fallbacks)) {
        if fb.api_key.as_deref().is_none_or(|v| v.trim().is_empty()) {
            fb.api_key = fb.credential_ref.as_deref().and_then(|reference| lookup_vault_credential_ref(&vault, reference));
        }
    }
}

/// Load applied config from `store` (hydrating API keys from `Vault`), falling back to
/// layered config file discovery (`.nola/config.jsonc` / `.nola/config.json` up to git root,
/// then `$HOME/.nola/config.jsonc` / `$HOME/.nola/config.json`).
/// Default commented starter template created once on first run when neither
/// `$NOLA_HOME/config.jsonc` nor `$NOLA_HOME/config.json` exists.
pub const DEFAULT_CONFIG_TEMPLATE: &str = r#"{
  // Nola v2 configuration template (supports JSONC comments & trailing commas).
  // Uncomment and fill in a model connection below, or run `nola config` for interactive setup.
  // Docs: https://github.com/stuartofmine/Nola
  "llm": {
    // "default_model": {
    //   "connection": "openai",
    //   "model": "gpt-6.2-sol",
    // },
    "connections": [
      // {
      //   "id": "openai",
      //   "endpoint": "https://api.openai.com/v1",
      //   "protocol": "responses",
      //   // Prefer api_key_env over inline secrets!
      //   "api_key_env": "OPENAI_API_KEY",
      //   "models": [
      //     {
      //       "id": "gpt-6.2-sol",
      //       "context_window": 1050000,
      //       "max_output_tokens": 128000,
      //     },
      //   ],
      // },
    ],
  },
  "network_policy": "allow",
  "max_iterations": 0,
  "instructions": [],
}
"#;

/// Create `$NOLA_HOME/config.jsonc` on first run if neither `config.jsonc` nor
/// `config.json` exists yet. Never overwrites existing user configuration.
pub fn ensure_default_config_template() -> Option<PathBuf> {
    let dir = default_home_dir().join(".nola");
    let jsonc = dir.join("config.jsonc");
    let json = dir.join("config.json");
    if jsonc.exists() || json.exists() {
        return None;
    }
    if fs::create_dir_all(&dir).is_err() {
        return None;
    }
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Ok(mut file) = opts.open(&jsonc) {
        use std::io::Write;
        if file.write_all(DEFAULT_CONFIG_TEMPLATE.as_bytes()).is_ok() {
            return Some(jsonc);
        }
    }
    None
}

pub fn load_config_from_file(path: &Path, store: &Store) -> Result<AppliedConfig, String> {
    let raw = read_config_file_safe(path)?;
    let clean = strip_jsonc(&raw);
    let mut cfg = parse_applied_config_json(&clean)
        .map_err(|e| format!("invalid config JSON/JSONC '{}': {e}", path.display()))?;
    hydrate_runtime_config(store, &mut cfg);
    Ok(cfg)
}

pub fn load_applied_config(store: &Store) -> AppliedConfig {
    if let Ok(Some(val)) = store.get_kv(KV_APPLIED_CONFIG) {
        if let Ok(mut cfg) = serde_json::from_value::<AppliedConfig>(val.clone()) {
            harvest_config_extras(&val, &mut cfg);
            hydrate_runtime_config(store, &mut cfg);
            return cfg;
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(discovered) = discover_config_path(&cwd) {
        if let Ok(raw) = read_config_file_safe(&discovered) {
            let clean = strip_jsonc(&raw);
            if let Ok(mut cfg) = parse_applied_config_json(&clean) {
                hydrate_runtime_config(store, &mut cfg);
                return cfg;
            }
        }
    } else {
        let _ = ensure_default_config_template();
    }
    AppliedConfig::default()
}

/// Backward-compatible alias for `load_applied_config`.
pub fn load_active_config(store: &Store) -> AppliedConfig {
    load_applied_config(store)
}

fn bound_key(env: Option<&str>, raw: Option<&str>) -> Option<String> {
    fn read(name: &str) -> Option<String> {
        std::env::var(name.trim()).ok().map(|k| k.trim().to_owned()).filter(|k| !k.is_empty())
    }
    env.and_then(read).or_else(|| {
        let key = raw?.trim();
        match key.strip_prefix("env:") {
            Some(name) => read(name),
            None => (!key.is_empty()).then(|| key.to_owned()),
        }
    })
}

pub(crate) fn resolve_connection_api_key(conn: &ConnectionConfig) -> Option<String> {
    bound_key(conn.api_key_env.as_deref(), conn.api_key.as_deref())
}

fn openai_key(endpoint: &str) -> Option<String> {
    let url = url::Url::parse(endpoint).ok()?;
    if url.scheme() != "https" || url.host_str() != Some("api.openai.com") || url.port_or_known_default() != Some(443) {
        return None;
    }
    bound_key(Some("OPENAI_API_KEY"), None)
}

pub fn connection_has_api_key(conn: &ConnectionConfig) -> bool {
    resolve_connection_api_key(conn).is_some()
}

impl LlmSection {
    /// Apply a partial edit without dropping model parameters or replacing a redacted credential.
    pub(crate) fn edit_connection(
        &mut self, id: &str, endpoint: Option<String>, protocol: Option<String>,
        model: Option<&str>, key: Option<String>, clear_key: bool,
    ) -> Result<&mut ConnectionConfig, &'static str> {
        let index = self.connections.iter().position(|c| c.id == id).unwrap_or(self.connections.len());
        if index == self.connections.len() {
            if endpoint.is_none() {
                return Err("--endpoint is required when creating a new connection");
            }
            self.connections.push(ConnectionConfig { id: id.to_owned(), ..Default::default() });
        }
        let conn = &mut self.connections[index];
        if let Some(url) = endpoint {
            conn.endpoint = url;
        }
        if protocol.is_some() {
            conn.protocol = protocol;
        }
        if clear_key {
            conn.api_key = None;
        } else if let Some(value) = key.filter(|s| !s.trim().is_empty()) {
            conn.api_key = Some(value);
        }
        if let Some(id) = model.filter(|id| !conn.models.iter().any(|m| m.id == *id)) {
            conn.models.push(ModelEntry { id: id.to_owned(), ..Default::default() });
        }
        Ok(conn)
    }
}

impl ConnectionConfig {
    pub(crate) fn model_protocol(&self) -> ModelProtocol {
        crate::model_catalog::model_protocol(
            self.protocol.as_deref().or(self.provider.as_deref()).unwrap_or_default(),
        )
    }

    /// Discovery and profile projection must not trigger network requests.
    pub(crate) fn model_capabilities(
        &self, id: &str, model: Option<&ModelEntry>, allow_net: bool,
    ) -> ModelCapabilities {
        let declared = model.and_then(|m| m.capabilities.as_ref());
        let mut caps = crate::model_catalog::infer_model_capabilities(id, declared);
        let (reasoning, levels) = crate::model_catalog::resolve_reasoning_capability(
            declared, &self.endpoint, id, caps.reasoning, &caps.supported_reasoning_levels, allow_net,
        );
        caps.reasoning = reasoning;
        caps.stream_reasoning = reasoning;
        caps.supports_reasoning_summary = reasoning;
        caps.supported_reasoning_levels = levels;
        caps.sampling_parameters = crate::model_catalog::resolve_sampling_parameters_capability(
            declared, &self.endpoint, id,
            model.is_some_and(|m| m.temperature.is_some() || m.top_p.is_some() || m.top_k.is_some()),
            allow_net,
        );
        caps
    }
}

/// Whitelist fields so new credential fields never enter HTTP responses by default.
fn public_fallbacks(fallbacks: &[FallbackRouteConfig]) -> Value {
    Value::Array(fallbacks.iter().map(|fb| json!({
        "connection": fb.connection, "model": fb.model, "endpoint": fb.endpoint,
        "protocol": fb.protocol, "api_key_env": fb.api_key_env, "credential_ref": fb.credential_ref
    })).collect())
}

pub fn redacted_llm_config(llm: &LlmSection) -> Value {
    let connections: Vec<_> = llm.connections.iter().map(|conn| {
        let configured = connection_has_api_key(conn);
        json!({
            "id": conn.id, "endpoint": conn.endpoint, "protocol": conn.protocol,
            "provider": conn.provider, "api_key": "", "api_key_env": conn.api_key_env,
            "hasApiKey": configured, "apiKeyConfigured": configured, "models": conn.models
        })
    }).collect();
    json!({"default_model": llm.default_model, "connections": connections})
}

pub fn redacted_applied_llm_config(cfg: &AppliedConfig) -> Value {
    let mut out = redacted_llm_config(&cfg.llm);
    for (index, conn) in cfg.llm.connections.iter().enumerate() {
        let row = &mut out["connections"][index];
        row["has_api_key"] = row["hasApiKey"].clone();
        let Some(ex) = cfg.connection_extras.get(&conn.id) else { continue };
        if let Some(name) = &ex.name { row["name"] = json!(name); }
        if let Some(reference) = &ex.credential_ref { row["credential_ref"] = json!(reference); }
        if !ex.fallbacks.is_empty() { row["fallbacks"] = public_fallbacks(&ex.fallbacks); }
        for (i, model) in conn.models.iter().enumerate() {
            if let Some(name) = ex.model_names.get(&model.id) {
                row["models"][i]["name"] = json!(name);
            }
        }
    }
    if !cfg.fallbacks.is_empty() { out["fallbacks"] = public_fallbacks(&cfg.fallbacks); }
    out
}

impl ConnectionConfig {
    fn route(&self, model: &str, allow_net: bool, has_credential_ref: bool) -> ModelRouteConfig {
        let entry = self.models.iter().find(|e| e.id == model);
        let api_key = resolve_connection_api_key(self).or_else(|| {
            if has_credential_ref || self.api_key_env.as_deref().is_some_and(|v| !v.trim().is_empty())
                || self.api_key.as_deref().is_some_and(|v| v.trim().starts_with("env:")) {
                return None;
            }
            openai_key(&self.endpoint)
        }).unwrap_or_default();
        ModelRouteConfig {
            connection_id: self.id.clone(),
            endpoint: self.endpoint.clone(),
            protocol: self.model_protocol(),
            model: model.to_owned(),
            api_key,
            context_window: crate::model_catalog::resolve_model_context_window(
                entry.and_then(|e| e.context_window), &self.endpoint, model, allow_net,
            ),
            compact_threshold_tokens: entry.and_then(|e| e.compact_threshold_tokens),
            max_output_tokens: crate::model_catalog::resolve_model_output_limit(
                entry.and_then(|e| e.max_output_tokens), &self.endpoint, model, allow_net,
            ),
            temperature: entry.and_then(|e| e.temperature),
            top_p: entry.and_then(|e| e.top_p),
            top_k: entry.and_then(|e| e.top_k),
            capabilities: self.model_capabilities(model, entry, allow_net),
            reasoning_effort: entry.and_then(|e| e.reasoning_effort.clone()),
            prompt_cache_key: Some(format!("nola-v2-{}", self.id)),
            headers: self.headers.clone(),
        }
    }

    fn matches_endpoint(&self, endpoint: &str) -> bool {
        self.endpoint.trim_end_matches('/') == endpoint.trim_end_matches('/')
    }
}

impl AppliedConfig {
    pub(crate) fn connection(&self, id: &str) -> Option<&ConnectionConfig> {
        self.llm.connections.iter().find(|c| c.id == id)
    }

    fn default_selection(&self) -> Option<(&ConnectionConfig, &str)> {
        self.llm.default_model.as_ref().and_then(|sel| {
            let conn = self.connection(&sel.connection)?;
            (sel.connection.starts_with("local:") || conn.models.iter().any(|m| m.id == sel.model))
                .then_some((conn, sel.model.as_str()))
        }).or_else(|| self.llm.connections.iter().find_map(|c| Some((c, c.models.first()?.id.as_str()))))
    }

    /// Split a qualified id only for a configured connection. A colon can also be a model tag.
    pub(crate) fn model_selection<'a>(&'a self, spec: &'a str) -> Option<(&'a ConnectionConfig, &'a str)> {
        if let Some((prefix, name)) = spec.split_once(':') {
            if let Some(conn) = self.connection(prefix.trim()).filter(|_| !name.trim().is_empty()) {
                return Some((conn, name.trim()));
            }
        }
        let preferred = self.default_selection().map(|(c, _)| c);
        preferred.into_iter().chain(&self.llm.connections)
            .find(|c| c.models.iter().any(|m| m.id == spec)).map(|conn| (conn, spec))
    }

    pub(crate) fn configured_route(&self, conn: &ConnectionConfig, model: &str) -> ModelRouteConfig {
        let bound = self.connection_extras.get(&conn.id).is_some_and(|ex| ex.credential_ref.is_some());
        let mut route = conn.route(model, self.network_policy.as_deref() != Some("deny"), bound);
        if let Some(value) = self.capability_override(&conn.id, route.protocol.as_str(), model) {
            let caps = &mut route.capabilities;
            caps.chat_output_token_field = serde_json::from_value(value["chatOutputTokenField"].clone()).ok();
            caps.sampling_requires_no_reasoning = value["samplingRequiresNoReasoning"] == true;
            caps.tool_calls = value["toolCalls"] == true;
            caps.image_input = value["imageInput"] == true;
            caps.sampling_parameters = value["samplingParameters"] == true;
            caps.reasoning = value["reasoning"] == true;
            caps.stream_reasoning = caps.reasoning;
            if !caps.reasoning {
                route.reasoning_effort = None;
                caps.supported_reasoning_levels.clear();
                caps.supports_reasoning_summary = false;
            }
        }
        route
    }

    pub(crate) fn capability_override(&self, id: &str, protocol: &str, model: &str) -> Option<&Value> {
        self.capability_overrides.get(id)?.get(&format!("{}:{model}", crate::model_catalog::wire_protocol(protocol)))
    }

    pub(crate) fn selected_route(&self, connection: Option<&str>, model: Option<&str>) -> Result<ModelRouteConfig, String> {
        if let Some(conn) = connection.and_then(|id| self.connection(id)) {
            let name = model.map(|s| s.split_once(':').filter(|(id, name)| *id == conn.id && !name.is_empty())
                .map_or(s, |(_, name)| name)).or_else(|| conn.models.first().map(|m| m.id.as_str()))
                .ok_or_else(|| format!("no model configured for connection '{}'", conn.id))?;
            return Ok(self.configured_route(conn, name));
        }
        if let Some(spec) = model {
            if let Some((conn, name)) = self.model_selection(spec) {
                return Ok(self.configured_route(conn, name));
            }
        }
        if let Some((conn, default)) = self.default_selection() {
            return Ok(self.configured_route(conn, model.unwrap_or(default)));
        }
        let (Ok(endpoint), Ok(default)) = (std::env::var("NOLA_LLM_ENDPOINT"), std::env::var("NOLA_LLM_MODEL")) else {
            return Err("no model configured. Run `nola config edit` to set a connection and default model, then retry. Nola reads the file on startup. You can also set NOLA_LLM_ENDPOINT and NOLA_LLM_MODEL.".into());
        };
        let model = model.unwrap_or(&default);
        let conn = ConnectionConfig {
            id: "env".into(), endpoint, protocol: std::env::var("NOLA_LLM_PROTOCOL").ok(),
            api_key: bound_key(Some("NOLA_API_KEY"), None),
            models: vec![ModelEntry {
                id: model.to_owned(),
                context_window: std::env::var("NOLA_LLM_CONTEXT_WINDOW").ok().and_then(|v| v.trim().parse().ok()),
                compact_threshold_tokens: std::env::var("NOLA_LLM_COMPACT_THRESHOLD_TOKENS").ok()
                    .and_then(|v| v.trim().parse().ok()).filter(|&v| v >= 1024),
                ..Default::default()
            }],
            ..Default::default()
        };
        Ok(self.configured_route(&conn, model))
    }

    /// Endpoint overrides may only inherit credentials bound to that same endpoint.
    pub(crate) fn endpoint_route(&self, endpoint: &str, model: &str, connection: Option<&str>) -> ModelRouteConfig {
        let matched = match connection {
            Some(id) => self.connection(id).filter(|c| c.matches_endpoint(endpoint)),
            None => self.llm.connections.iter().find(|c| c.matches_endpoint(endpoint) && c.models.iter().any(|m| m.id == model))
                .or_else(|| self.llm.connections.iter().find(|c| c.matches_endpoint(endpoint))),
        };
        if let Some(conn) = matched {
            return self.configured_route(conn, model);
        }
        let conn = ConnectionConfig {
            id: connection.unwrap_or("host").to_owned(),
            endpoint: endpoint.to_owned(),
            api_key: bound_key(Some("NOLA_API_KEY"), None),
            ..Default::default()
        };
        self.configured_route(&conn, model)
    }
}

pub fn resolve_model_route(cfg: &AppliedConfig) -> Result<ModelRouteConfig, String> {
    cfg.selected_route(None, None)
}

/// A run keeps its config snapshot, but the active connection may change within it.
pub(crate) fn fallback_resolver(cfg: &AppliedConfig) -> Option<nola_engine::FallbackResolver> {
    if cfg.fallbacks.is_empty() && cfg.connection_extras.values().all(|ex| ex.fallbacks.is_empty()) {
        return None;
    }
    let cfg = cfg.clone();
    Some(std::sync::Arc::new(move |route| resolve_fallback_routes(&cfg, route)))
}

pub fn resolve_fallback_routes(cfg: &AppliedConfig, route: &ModelRouteConfig) -> Vec<ModelRouteConfig> {
    if matches!(route.protocol, ModelProtocol::SiwcResponses | ModelProtocol::AntigravityAcp) {
        return Vec::new();
    }
    let scoped = cfg.connection(&route.connection_id)
        .filter(|conn| conn.matches_endpoint(&route.endpoint))
        .and_then(|conn| cfg.connection_extras.get(&conn.id));
    scoped.into_iter().flat_map(|ex| &ex.fallbacks).chain(&cfg.fallbacks).filter_map(|fb| {
        let conn = fb.connection.as_deref().and_then(|id| cfg.connection(id));
        let model = fb.model.as_deref().or_else(|| Some(conn?.models.first()?.id.as_str()))?;
        let endpoint = fb.endpoint.as_deref().or_else(|| Some(conn?.endpoint.as_str()))?;
        if model.trim().is_empty() || endpoint.trim().is_empty() { return None; }
        let mut fallback = match conn.filter(|c| c.matches_endpoint(endpoint)) {
            Some(c) => cfg.configured_route(c, model),
            None => cfg.configured_route(&ConnectionConfig {
                id: fb.connection.clone().unwrap_or_else(|| "fallback".into()),
                endpoint: endpoint.to_owned(),
                ..Default::default()
            }, model),
        };
        if let Some(protocol) = &fb.protocol {
            fallback.protocol = crate::model_catalog::model_protocol(protocol);
        }
        if fb.api_key_env.is_some() || fb.api_key.is_some() || fb.credential_ref.is_some() {
            fallback.api_key = bound_key(fb.api_key_env.as_deref(), fb.api_key.as_deref()).unwrap_or_default();
        }
        Some(fallback)
    }).collect()
}

pub(crate) fn resolve_requested_model_selection(
    store: &Store,
    cfg: &crate::config::AppliedConfig,
    mid: &str,
) -> Option<(String, String)> {
    // 1. Check `web_model_profiles` (handles user-created remote model UUIDs!)
    if let Ok(Some(Value::Array(profiles))) = store.get_kv("web_model_profiles") {
        if let Some(prof) = profiles.iter().find(|p| {
            p.str_any(&["id"]) == Some(mid)
                || p.str_any(&["profile_id"]) == Some(mid)
        }) {
            if prof["enabled"] == false || prof.pointer("/endpoint/enabled") == Some(&Value::Bool(false)) {
                return None;
            }
            let ep_id = prof
                .pointer("/endpoint/id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let model_name = prof.str_any(&["modelName", "model_name", "modelId"])
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let (Some(cid), Some(mname)) = (ep_id, model_name) {
                if cfg.llm.connections.iter().any(|c| c.id == cid) {
                    return Some((cid.to_string(), mname.to_string()));
                }
            }
        }
    }
    if let Some((conn, name)) = cfg.model_selection(mid) {
        return Some((conn.id.clone(), name.to_owned()));
    }
    // 3. Match running local models in LocalModelProcessManager cleanly
    let running = nola_modules::LocalModelProcessManager::global().list_running_models();
    let stripped_local = mid.strip_prefix("local:").unwrap_or(mid);
    if let Some(rt) = running.iter().find(|r| {
        let rid = r.str_any(&["id"]).unwrap_or("");
        let rmodel = r.str_any(&["model"]).unwrap_or("");
        rid == mid || rid == stripped_local || rmodel == mid
    }) {
        if let Some(rid) = rt.str_any(&["id"])
            .filter(|s| !s.is_empty())
        {
            let conn_id = format!("local:{rid}");
            let served_model = cfg
                .llm
                .connections
                .iter()
                .find(|c| c.id == conn_id)
                .and_then(|c| c.models.first().map(|m| m.id.clone()))
                .or_else(|| {
                    rt.str_any(&["model"])
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                })
                .unwrap_or_else(|| rid.to_string());
            return Some((conn_id, served_model));
        }
    }
    None
}

static SHARED_LLM_CLIENT_300: std::sync::OnceLock<nola_llm::LlmClient> =
    std::sync::OnceLock::new();

pub(crate) fn shared_llm_client(timeout: u64) -> Result<nola_llm::LlmClient, nola_llm::LlmError> {
    if timeout == 300 {
        if let Some(client) = SHARED_LLM_CLIENT_300.get() {
            return Ok(client.clone());
        }
        let client = nola_llm::LlmClient::new(timeout)?;
        let _ = SHARED_LLM_CLIENT_300.set(client.clone());
        return Ok(SHARED_LLM_CLIENT_300.get().cloned().unwrap_or(client));
    }
    nola_llm::LlmClient::new(timeout)
}

pub(crate) fn http_model_caller(timeout: u64) -> Result<nola_engine::HttpModelCaller, nola_llm::LlmError> {
    Ok(
        nola_engine::HttpModelCaller::from_client(shared_llm_client(timeout)?)
            .with_expert_route_resolver(resolve_expert_route),
    )
}

fn resolve_expert_route(store: &Store, parent: &ModelRouteConfig, selection: &str) -> Result<ModelRouteConfig, String> {
    if selection == parent.model {
        return Ok(parent.clone());
    }
    let cfg = load_active_config(store);
    let (connection, model) = resolve_requested_model_selection(store, &cfg, selection)
        .ok_or_else(|| format!("unknown expert model: {selection}"))?;
    if let Some(local) = connection.strip_prefix("local:") {
        let conn = crate::model_control::routing::local_connection(store, &cfg, Some(local))?;
        return Ok(cfg.configured_route(&conn, &conn.models[0].id));
    }
    let config = cfg.llm.connections.iter()
        .find(|c| c.id == connection && c.models.iter().any(|m| m.id == model))
        .ok_or_else(|| format!("unavailable expert model: {selection}"))?;
    if connection == parent.connection_id && model == parent.model {
        return Ok(parent.clone());
    }
    Ok(cfg.configured_route(config, &model))
}

/// Build the immutable Turn-0 frozen system prompt prefix (NEVER mutated mid-session).
pub fn build_frozen_system_blocks(
    workspace_root: &Path,
    cfg: &AppliedConfig,
) -> Vec<FrozenSystemBlock> {
    frozen_system_blocks_for_run(workspace_root, cfg, true)
}

pub(crate) fn frozen_system_blocks_for_run(
    workspace_root: &Path,
    cfg: &AppliedConfig,
    tools_enabled: bool,
) -> Vec<FrozenSystemBlock> {
    frozen_system_blocks_with_options(workspace_root, cfg, tools_enabled, true)
}

pub(crate) const VISUAL_DIAGRAM_GUIDANCE: &str =
    "- Visual diagrams (priority: A2UI > Mermaid > SVG): Nola natively renders `mermaid` (v11 Neo) and fenced `svg` blocks across web, macOS, iOS, and Android.\n\
      1) Interactive controls, forms, checklists, or comparisons -> use `render_ui_surface` (A2UI).\n\
      2) Flowcharts, architecture diagrams, sequence/state/ER/Gantt diagrams -> prefer a fenced `mermaid` block. Keep node IDs concise and consistent, and DO NOT add `classDef` or `style` lines with hardcoded fill/stroke/color values — Nola's built-in Mermaid v11 Neo theme styles nodes automatically for both light and dark modes.\n\
      3) Custom vector illustrations, icons, or compact conceptual graphics (<=6 elements) or when the user explicitly requests SVG -> use a fenced `svg` block with an explicit `viewBox`, generous padding, and pure static SVG only (no `<script>`, `<foreignObject>`, `on*` handlers, or external URLs).\n";

pub(crate) fn frozen_system_blocks_with_options(
    workspace_root: &Path,
    cfg: &AppliedConfig,
    tools_enabled: bool,
    supports_a2ui: bool,
) -> Vec<FrozenSystemBlock> {
    let ui_guidance = if supports_a2ui {
        format!(
            "- Interactive UI (A2UI): You can render native interactive UI cards directly inside the conversation with `render_ui_surface` (auto-allowed, no confirmation prompt). Proactively call `render_ui_surface` instead of plain-text questionnaires or static bullet lists whenever interactive controls make the reply faster and clearer — e.g. multi-field forms, trip/schedule/budget planners, preference or parameter configurators (sliders, choice pickers, checkboxes, date/time pickers), tabbed side-by-side comparisons when comparing 2+ options/tools/plans for the user to pick, interactive checklists, quizzes, or actionable decision cards. Once rendered, do NOT duplicate the form or option table in markdown text — write only a concise 1-2 sentence intro. Use plain text for simple Q&A or explanations.\n{VISUAL_DIAGRAM_GUIDANCE}"
        )
    } else {
        "- Terminal interaction: This terminal client does NOT render graphical UI cards. When asking the user to choose among options or answer a clarifying question, use `request_user_input` (interactive terminal selector) or concise numbered text options.\n".to_string()
    };
    let text = if tools_enabled {
        format!(
            "You are Nola, a local-first personal AI assistant and software engineering agent.\n\
             Workspace root: {}\n\
             Principles:\n\
             - For greetings, general questions, or conversation that does not reference workspace files, answer directly without running workspace exploration tools (such as list_dir, glob, or bash).\n\
             {ui_guidance}\
             - Workspace switching: Only call `set_workspace` when the user asks you to work on a local repository or folder OUTSIDE the current `Workspace root` (never call `set_workspace` with the current workspace root or a subdirectory already inside it; it takes effect immediately in this turn).\n\
             - Inspect files before editing; make surgical, verified changes when working on a codebase or files.\n\
             - Use the requested tool and respect explicit tool limits. If its schema is missing, call tool_search by exact name and wait for the result. Never issue dummy calls or substitute another tool without permission.\n\
             - Use browser for browser interactions, rendered pages and Chrome sessions. Keep the requested target. Never substitute web_fetch, bash or computer for a requested browser. Use web_fetch for direct public text retrieval.\n\
             - Progress transparency: For multi-step research or engineering tasks, briefly state in one short sentence (in the user's language) what you are about to check or do before key tool batches, and include a concise `description` on `bash`, `web_search`, `web_fetch`, and `browser` calls. Skip preamble for trivial single-step lookups.\n\
             - Never use bash, grep, or sqlite3 to probe Nola's own internal application data directories (~/.nola, Application Support/Nola/State, nola*.db, or vault files); use Nola's built-in tools instead.\n\
             - Verify your work with real tests/commands before concluding engineering tasks.",
            workspace_root.display()
        )
    } else {
        "You are Nola, a local-first personal AI assistant. Tools are disabled for this turn. Answer the user directly using the conversation. If a task requires external access, explain the limitation.".into()
    };
    let mut blocks = vec![FrozenSystemBlock {
        id: "nola_core_v2".into(),
        text,
    }];
    if !cfg.instructions.is_empty() {
        blocks.push(FrozenSystemBlock {
            id: "host_instructions".into(),
            text: cfg.instructions.join("\n\n"),
        });
    }
    blocks
}

#[cfg(test)]
mod explicit_config_tests {
    use super::*;

    #[test]
    fn load_config_from_file_honors_explicit_limits_and_modalities() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nola.db");
        let store = Store::open(&db_path).unwrap();
        let cfg_path = dir.path().join("hlb-config.json");
        fs::write(
            &cfg_path,
            serde_json::to_string_pretty(&json!({
                "llm": {
                    "default_model": {
                        "connection": "hlb",
                        "model": "RecursiveSI/flint"
                    },
                    "connections": [{
                        "id": "hlb",
                        "endpoint": "http://127.0.0.1:4000/v1",
                        "protocol": "openai_chat",
                        "api_key_env": "HLB_TEST_KEY",
                        "models": [{
                            "id": "RecursiveSI/flint",
                            "context_window": 262144,
                            "max_output_tokens": 262144,
                            "capabilities": {
                                "image_input": false,
                                "reasoning": true
                            }
                        }]
                    }]
                },
                "network_policy": "allow",
                "max_iterations": 0
            }))
            .unwrap(),
        )
        .unwrap();

        let cfg = load_config_from_file(&cfg_path, &store).unwrap();
        let route = resolve_model_route(&cfg).unwrap();
        assert_eq!(route.model, "RecursiveSI/flint");
        assert_eq!(route.context_window, 262_144);
        assert_eq!(route.max_output_tokens, Some(262_144));
        assert!(!route.capabilities.image_input);
        assert!(route.capabilities.reasoning);
    }
}
