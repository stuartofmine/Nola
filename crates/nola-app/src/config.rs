// SPDX-License-Identifier: Apache-2.0
//! Configuration loader, Vault-backed secret persistence, layered config discovery,
//! schema validation, and route resolver supporting Nola JSON/JSONC configs
//! (including Harbor/Terminal-Bench `model apply-config` payloads).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use nola_store::{Store, Vault};
use nola_types::{FrozenSystemBlock, ModelCapabilities, ModelProtocol, ModelRouteConfig};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const KV_APPLIED_CONFIG: &str = "nola_v2_applied_config";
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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

fn open_vault_for_store(store: &Store) -> Result<Vault, String> {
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
            let Some(cid) = c
                .get("id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let entry = cfg.connection_extras.entry(cid.to_string()).or_default();
            if let Some(name) = c
                .get("name")
                .or_else(|| c.get("display_name"))
                .or_else(|| c.get("displayName"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.name = Some(name.to_string());
            }
            if let Some(cred_ref) = c
                .get("credential_ref")
                .or_else(|| c.get("credentialRef"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                entry.credential_ref = Some(cred_ref.to_string());
            }
            let conn_fallbacks = parse_fallback_array(c.get("fallbacks"));
            if !conn_fallbacks.is_empty() {
                entry.fallbacks = conn_fallbacks;
            }
            if let Some(models) = c.get("models").and_then(|v| v.as_array()) {
                for m in models {
                    let Some(mid) = m
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if let Some(mname) = m
                        .get("name")
                        .or_else(|| m.get("display_name"))
                        .or_else(|| m.get("displayName"))
                        .and_then(|v| v.as_str())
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
    validate_config(cfg)?;
    let vault = open_vault_for_store(store)?;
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

    // Also strip any literal plaintext api_key inside fallback entries before writing to kv.
    for fb in &mut persisted.fallbacks {
        if let Some(raw) = fb.api_key.as_deref().map(str::trim) {
            if !raw.is_empty() && !raw.starts_with("env:") {
                let fb_key = format!(
                    "fallback_key:{}:{}",
                    fb.connection.as_deref().unwrap_or("default"),
                    fb.model.as_deref().unwrap_or("default")
                );
                let _ = vault.set_secret(&fb_key, raw);
                fb.credential_ref = Some(fb_key);
                fb.api_key = None;
            }
        }
    }
    for (cid, ex) in &mut persisted.connection_extras {
        for (idx, fb) in ex.fallbacks.iter_mut().enumerate() {
            if let Some(raw) = fb.api_key.as_deref().map(str::trim) {
                if !raw.is_empty() && !raw.starts_with("env:") {
                    let fb_key = format!("fallback_key:{cid}:{idx}");
                    let _ = vault.set_secret(&fb_key, raw);
                    fb.credential_ref = Some(fb_key);
                    fb.api_key = None;
                }
            }
        }
    }

    let val = serde_json::to_value(&persisted).map_err(|e| e.to_string())?;
    store
        .set_kv(KV_APPLIED_CONFIG, &val)
        .map_err(|e| e.to_string())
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
    hydrate_secrets_from_vault(store, &mut cfg);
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

/// Hydrate connection API keys from the AES-256-GCM `Vault` (honoring `credential_ref` /
/// `credentialRef` first, then `model_conn_key:<id>`, and preserving any legacy plaintext key
/// still in `kv` for graceful backward-compatible fallback until the next save migrates it).
fn hydrate_secrets_from_vault(store: &Store, cfg: &mut AppliedConfig) {
    let Ok(vault) = open_vault_for_store(store) else {
        return;
    };
    for conn in &mut cfg.llm.connections {
        let needs_hydration = conn
            .api_key
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true);
        if needs_hydration {
            if let Some(cred_ref) = cfg
                .connection_extras
                .get(&conn.id)
                .and_then(|e| e.credential_ref.as_deref())
            {
                if let Some(secret) = lookup_vault_credential_ref(&vault, cred_ref) {
                    conn.api_key = Some(secret);
                    continue;
                }
            }
            if let Ok(Some(secret)) = vault.get_secret(&vault_secret_key(&conn.id)) {
                if !secret.trim().is_empty() {
                    conn.api_key = Some(secret);
                }
            }
        }
    }
    for fb in &mut cfg.fallbacks {
        if fb
            .api_key
            .as_deref()
            .map(|s| s.trim().is_empty())
            .unwrap_or(true)
        {
            if let Some(cred_ref) = fb.credential_ref.as_deref() {
                if let Some(secret) = lookup_vault_credential_ref(&vault, cred_ref) {
                    fb.api_key = Some(secret);
                }
            }
        }
    }
    for ex in cfg.connection_extras.values_mut() {
        for fb in &mut ex.fallbacks {
            if fb
                .api_key
                .as_deref()
                .map(|s| s.trim().is_empty())
                .unwrap_or(true)
            {
                if let Some(cred_ref) = fb.credential_ref.as_deref() {
                    if let Some(secret) = lookup_vault_credential_ref(&vault, cred_ref) {
                        fb.api_key = Some(secret);
                    }
                }
            }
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
    hydrate_secrets_from_vault(store, &mut cfg);
    Ok(cfg)
}

pub fn load_applied_config(store: &Store) -> AppliedConfig {
    if let Ok(Some(val)) = store.get_kv(KV_APPLIED_CONFIG) {
        if let Ok(mut cfg) = serde_json::from_value::<AppliedConfig>(val.clone()) {
            harvest_config_extras(&val, &mut cfg);
            hydrate_secrets_from_vault(store, &mut cfg);
            return cfg;
        }
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(discovered) = discover_config_path(&cwd) {
        if let Ok(raw) = read_config_file_safe(&discovered) {
            let clean = strip_jsonc(&raw);
            if let Ok(mut cfg) = parse_applied_config_json(&clean) {
                hydrate_secrets_from_vault(store, &mut cfg);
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

/// Returns true if a connection currently has a configured credential (Vault/literal key or non-empty env var).
pub fn connection_has_api_key(conn: &ConnectionConfig) -> bool {
    if let Some(env_name) = &conn.api_key_env {
        if std::env::var(env_name)
            .ok()
            .is_some_and(|v| !v.trim().is_empty())
        {
            return true;
        }
    }
    if let Some(raw) = &conn.api_key {
        let trimmed = raw.trim();
        if let Some(env_name) = trimmed.strip_prefix("env:") {
            return std::env::var(env_name.trim())
                .ok()
                .is_some_and(|v| !v.trim().is_empty());
        }
        return !trimmed.is_empty();
    }
    false
}

/// Serialize `LlmSection` for public HTTP APIs with all plaintext `api_key` values stripped to `""`
/// and explicit `hasApiKey` / `apiKeyConfigured` booleans exposed instead.
pub fn redacted_llm_config(llm: &LlmSection) -> Value {
    let connections: Vec<Value> = llm
        .connections
        .iter()
        .map(|conn| {
            let configured = connection_has_api_key(conn);
            json!({
                "id": conn.id,
                "endpoint": conn.endpoint,
                "protocol": conn.protocol,
                "provider": conn.provider,
                "api_key": "",
                "api_key_env": conn.api_key_env,
                "hasApiKey": configured,
                "apiKeyConfigured": configured,
                "models": conn.models
            })
        })
        .collect();
    json!({
        "default_model": llm.default_model,
        "connections": connections
    })
}

/// Serialize `AppliedConfig`'s LLM section with all plaintext `api_key` values stripped,
/// preserving connection `name`, `credential_ref`, per-model `name`, and `fallbacks`.
pub fn redacted_applied_llm_config(cfg: &AppliedConfig) -> Value {
    let connections: Vec<Value> = cfg
        .llm
        .connections
        .iter()
        .map(|conn| {
            let configured = connection_has_api_key(conn);
            let extras = cfg.connection_extras.get(&conn.id);
            let models: Vec<Value> = conn
                .models
                .iter()
                .map(|m| {
                    let mut mv = serde_json::to_value(m).unwrap_or_else(|_| json!({"id": m.id}));
                    if let Some(mname) = extras.and_then(|e| e.model_names.get(&m.id)) {
                        if let Some(obj) = mv.as_object_mut() {
                            obj.insert("name".into(), json!(mname));
                        }
                    }
                    mv
                })
                .collect();
            let mut obj = json!({
                "id": conn.id,
                "endpoint": conn.endpoint,
                "protocol": conn.protocol,
                "provider": conn.provider,
                "api_key": "",
                "api_key_env": conn.api_key_env,
                "hasApiKey": configured,
                "apiKeyConfigured": configured,
                "has_api_key": configured,
                "models": models
            });
            if let Some(ex) = extras {
                if let Some(map) = obj.as_object_mut() {
                    if let Some(ref name) = ex.name {
                        map.insert("name".into(), json!(name));
                    }
                    if let Some(ref cred_ref) = ex.credential_ref {
                        map.insert("credential_ref".into(), json!(cred_ref));
                    }
                    if !ex.fallbacks.is_empty() {
                        let fbs: Vec<Value> = ex
                            .fallbacks
                            .iter()
                            .map(|fb| {
                                json!({
                                    "connection": fb.connection,
                                    "model": fb.model,
                                    "endpoint": fb.endpoint,
                                    "protocol": fb.protocol,
                                    "api_key_env": fb.api_key_env,
                                    "credential_ref": fb.credential_ref
                                })
                            })
                            .collect();
                        map.insert("fallbacks".into(), Value::Array(fbs));
                    }
                }
            }
            obj
        })
        .collect();
    let fallbacks: Vec<Value> = cfg
        .fallbacks
        .iter()
        .map(|fb| {
            json!({
                "connection": fb.connection,
                "model": fb.model,
                "endpoint": fb.endpoint,
                "protocol": fb.protocol,
                "api_key_env": fb.api_key_env,
                "credential_ref": fb.credential_ref
            })
        })
        .collect();
    let mut out = json!({
        "default_model": cfg.llm.default_model,
        "connections": connections
    });
    if !fallbacks.is_empty() {
        out["fallbacks"] = Value::Array(fallbacks);
    }
    out
}

/// Resolve any configured fallback routes (from the active connection's `fallbacks` and
/// top-level `cfg.fallbacks`) into concrete `ModelRouteConfig` entries.
pub fn resolve_fallback_routes(cfg: &AppliedConfig) -> Vec<ModelRouteConfig> {
    let mut specs: Vec<FallbackRouteConfig> = Vec::new();
    if let Some(sel) = &cfg.llm.default_model {
        if let Some(ex) = cfg.connection_extras.get(&sel.connection) {
            specs.extend(ex.fallbacks.iter().cloned());
        }
    }
    specs.extend(cfg.fallbacks.iter().cloned());

    let mut routes = Vec::new();
    for fb in specs {
        if let Some(conn_id) = fb.connection.as_deref().filter(|s| !s.trim().is_empty()) {
            if let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == conn_id) {
                let model_id = fb
                    .model
                    .clone()
                    .or_else(|| conn.models.first().map(|m| m.id.clone()))
                    .unwrap_or_default();
                if model_id.is_empty() {
                    continue;
                }
                let entry = conn.models.iter().find(|m| m.id == model_id);
                let proto_raw = fb
                    .protocol
                    .as_deref()
                    .or(conn.protocol.as_deref())
                    .or(conn.provider.as_deref())
                    .unwrap_or("chat_completions");
                let protocol = ModelProtocol::parse(proto_raw).unwrap_or(ModelProtocol::OpenAiChat);
                let resolved_endpoint = fb.endpoint.clone().unwrap_or_else(|| conn.endpoint.clone());
                let resolved_ctx = crate::model_catalog::resolve_model_context_window(
                    entry.and_then(|e| e.context_window),
                    &resolved_endpoint,
                    &model_id,
                    cfg.network_policy.as_deref() != Some("deny"),
                );
                let mut fb_caps = entry
                    .and_then(|e| e.capabilities.clone())
                    .unwrap_or_default();
                let fb_temp = entry.and_then(|e| e.temperature);
                let fb_top_p = entry.and_then(|e| e.top_p);
                let fb_top_k = entry.and_then(|e| e.top_k);
                fb_caps.sampling_parameters =
                    crate::model_catalog::resolve_sampling_parameters_capability(
                        entry.and_then(|e| e.capabilities.as_ref()),
                        &resolved_endpoint,
                        &model_id,
                        fb_temp.is_some() || fb_top_p.is_some() || fb_top_k.is_some(),
                        cfg.network_policy.as_deref() != Some("deny"),
                    );
                routes.push(ModelRouteConfig {
                    connection_id: conn.id.clone(),
                    endpoint: resolved_endpoint,
                    protocol,
                    model: model_id,
                    api_key: resolve_api_key(conn),
                    context_window: resolved_ctx,
                    compact_threshold_tokens: entry.and_then(|e| e.compact_threshold_tokens),
                    max_output_tokens: entry.and_then(|e| e.max_output_tokens),
                    temperature: fb_temp,
                    top_p: fb_top_p,
                    top_k: fb_top_k,
                    capabilities: fb_caps,
                    reasoning_effort: entry.and_then(|e| e.reasoning_effort.clone()),
                    prompt_cache_key: Some(format!("nola-v2-{}", conn.id)),
                });
                continue;
            }
        }
        if let (Some(ep), Some(model_id)) = (
            fb.endpoint.as_deref().filter(|s| !s.trim().is_empty()),
            fb.model.as_deref().filter(|s| !s.trim().is_empty()),
        ) {
            let protocol = fb
                .protocol
                .as_deref()
                .and_then(ModelProtocol::parse)
                .unwrap_or(ModelProtocol::OpenAiChat);
            let api_key = fb
                .api_key_env
                .as_deref()
                .and_then(|k| std::env::var(k).ok())
                .filter(|v| !v.trim().is_empty())
                .or_else(|| {
                    fb.api_key.as_deref().map(|raw| {
                        if let Some(env_name) = raw.strip_prefix("env:") {
                            std::env::var(env_name.trim()).unwrap_or_default()
                        } else {
                            raw.to_string()
                        }
                    })
                })
                .unwrap_or_default();
            let resolved_ctx = crate::model_catalog::resolve_model_context_window(
                None,
                ep,
                model_id,
                cfg.network_policy.as_deref() != Some("deny"),
            );
            routes.push(ModelRouteConfig {
                connection_id: fb.connection.unwrap_or_else(|| "fallback".into()),
                endpoint: ep.to_string(),
                protocol,
                model: model_id.to_string(),
                api_key,
                context_window: resolved_ctx,
                compact_threshold_tokens: None,
                max_output_tokens: None,
                temperature: None,
                top_p: None,
                top_k: None,
                capabilities: ModelCapabilities::default(),
                reasoning_effort: None,
                prompt_cache_key: Some("nola-v2-fallback".into()),
            });
        }
    }
    routes
}

pub(crate) fn resolve_requested_model_selection(
    store: &Store,
    cfg: &crate::config::AppliedConfig,
    mid: &str,
) -> Option<(String, String)> {
    // 1. Check `web_model_profiles` (handles user-created remote model UUIDs!)
    if let Ok(Some(Value::Array(profiles))) = store.get_kv("web_model_profiles") {
        if let Some(prof) = profiles.iter().find(|p| {
            p.get("id").and_then(|v| v.as_str()) == Some(mid)
                || p.get("profile_id").and_then(|v| v.as_str()) == Some(mid)
        }) {
            if prof["enabled"] == false || prof.pointer("/endpoint/enabled") == Some(&Value::Bool(false)) {
                return None;
            }
            let ep_id = prof
                .pointer("/endpoint/id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let model_name = prof
                .get("modelName")
                .or_else(|| prof.get("model_name"))
                .or_else(|| prof.get("modelId"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if let (Some(cid), Some(mname)) = (ep_id, model_name) {
                if cfg.llm.connections.iter().any(|c| c.id == cid) {
                    return Some((cid.to_string(), mname.to_string()));
                }
            }
        }
    }
    // 2. Check `conn_id:model_id` ONLY when `conn_id` matches a real `connection.id`
    //    (so model names like `llama3:8b` are NEVER split incorrectly!)
    if let Some((conn_id, model_name)) = mid.split_once(':') {
        if !model_name.is_empty() && cfg.llm.connections.iter().any(|c| c.id == conn_id) {
            return Some((conn_id.to_string(), model_name.to_string()));
        }
    }
    // 3. Direct match on any connection's model list
    if let Some(conn) = cfg
        .llm
        .connections
        .iter()
        .find(|c| c.models.iter().any(|m| m.id == mid))
    {
        return Some((conn.id.clone(), mid.to_string()));
    }
    // 4. Match running local models in LocalModelProcessManager cleanly
    let running = nola_modules::LocalModelProcessManager::global().list_running_models();
    let stripped_local = mid.strip_prefix("local:").unwrap_or(mid);
    if let Some(rt) = running.iter().find(|r| {
        let rid = r.get("id").and_then(|v| v.as_str()).unwrap_or("");
        let rmodel = r.get("model").and_then(|v| v.as_str()).unwrap_or("");
        rid == mid || rid == stripped_local || rmodel == mid
    }) {
        if let Some(rid) = rt
            .get("id")
            .and_then(|v| v.as_str())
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
                    rt.get("model")
                        .and_then(|v| v.as_str())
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
    let mut cfg = load_active_config(store);
    let (connection, model) = resolve_requested_model_selection(store, &cfg, selection)
        .ok_or_else(|| format!("unknown expert model: {selection}"))?;
    if let Some(local) = connection.strip_prefix("local:") {
        let running = nola_modules::LocalModelProcessManager::global().list_running_models();
        let runtime = running.iter().find(|item| item["id"] == local)
            .ok_or_else(|| format!("local model is not running: {local}"))?;
        let endpoint = runtime["endpoint"].as_str().ok_or_else(|| format!("missing local model endpoint: {local}"))?;
        return Ok(ModelRouteConfig {
            connection_id: connection.clone(),
            endpoint: format!("{}/v1", endpoint.trim_end_matches('/')),
            protocol: ModelProtocol::OpenAiChat,
            model: runtime["model"].as_str().unwrap_or(&model).into(),
            api_key: String::new(),
            context_window: runtime["context_window"].as_u64().unwrap_or(32768) as usize,
            compact_threshold_tokens: runtime["compact_threshold_tokens"]
                .as_u64()
                .map(|v| v as usize)
                .filter(|&v| v >= 1_024),
            max_output_tokens: None, temperature: None, top_p: None, top_k: None, capabilities: ModelCapabilities::default(),
            reasoning_effort: None, prompt_cache_key: None,
        });
    }
    let config = cfg.llm.connections.iter()
        .find(|c| c.id == connection && c.models.iter().any(|m| m.id == model))
        .ok_or_else(|| format!("unavailable expert model: {selection}"))?;
    if connection == parent.connection_id && model == parent.model {
        return Ok(parent.clone());
    }
    let has_binding = connection_has_api_key(config);
    let official = reqwest::Url::parse(&config.endpoint).is_ok_and(|url|
        url.scheme() == "https" && url.host_str() == Some("api.openai.com") && url.port_or_known_default() == Some(443)
    );
    cfg.llm.default_model = Some(DefaultModelSelection { connection, model });
    let mut route = resolve_model_route(&cfg)?;
    if !has_binding && !official && route.connection_id != parent.connection_id {
        route.api_key.clear();
    }
    Ok(route)
}

/// Resolve the active `ModelRouteConfig` from `AppliedConfig` + environment fallbacks.
pub fn resolve_model_route(cfg: &AppliedConfig) -> Result<ModelRouteConfig, String> {
    let resolved_selection: Option<(String, String)> = cfg
        .llm
        .default_model
        .as_ref()
        .filter(|sel| {
            cfg.llm.connections.iter().any(|c| {
                c.id == sel.connection
                    && (sel.connection.starts_with("local:")
                        || c.models.iter().any(|m| m.id == sel.model))
            })
        })
        .map(|sel| (sel.connection.clone(), sel.model.clone()))
        .or_else(|| {
            cfg.llm.connections.iter().find_map(|c| {
                c.models
                    .first()
                    .map(|m| (c.id.clone(), m.id.clone()))
            })
        });

    if let Some((sel_connection, sel_model)) = resolved_selection {
        if let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == sel_connection) {
            let entry = conn.models.iter().find(|m| m.id == sel_model);
            let proto_raw = conn
                .protocol
                .as_deref()
                .or(conn.provider.as_deref())
                .unwrap_or("chat_completions");
            let protocol = ModelProtocol::parse(proto_raw).unwrap_or(ModelProtocol::OpenAiChat);
            let api_key = resolve_api_key(conn);
            let mut caps = crate::web_api::infer_model_capabilities(
                &sel_model,
                entry.and_then(|e| e.capabilities.as_ref()),
            );
            let allow_net = cfg.network_policy.as_deref() != Some("deny");
            let (resolved_reasoning, resolved_reasoning_levels) =
                crate::model_catalog::resolve_reasoning_capability(
                    entry.and_then(|e| e.capabilities.as_ref()),
                    &conn.endpoint,
                    &sel_model,
                    caps.reasoning,
                    &caps.supported_reasoning_levels,
                    allow_net,
                );
            caps.reasoning = resolved_reasoning;
            caps.stream_reasoning = resolved_reasoning;
            caps.supports_reasoning_summary = resolved_reasoning;
            caps.supported_reasoning_levels = resolved_reasoning_levels;
            let temp = entry.and_then(|e| e.temperature);
            let top_p = entry.and_then(|e| e.top_p);
            let top_k = entry.and_then(|e| e.top_k);
            caps.sampling_parameters =
                crate::model_catalog::resolve_sampling_parameters_capability(
                    entry.and_then(|e| e.capabilities.as_ref()),
                    &conn.endpoint,
                    &sel_model,
                    temp.is_some() || top_p.is_some() || top_k.is_some(),
                    allow_net,
                );
            let resolved_ctx = crate::model_catalog::resolve_model_context_window(
                entry.and_then(|e| e.context_window),
                &conn.endpoint,
                &sel_model,
                allow_net,
            );
            let resolved_max_out = crate::model_catalog::resolve_model_output_limit(
                entry.and_then(|e| e.max_output_tokens),
                &conn.endpoint,
                &sel_model,
                allow_net,
            );
            return Ok(ModelRouteConfig {
                connection_id: conn.id.clone(),
                endpoint: conn.endpoint.clone(),
                protocol,
                model: sel_model,
                api_key,
                context_window: resolved_ctx,
                compact_threshold_tokens: entry.and_then(|e| e.compact_threshold_tokens),
                max_output_tokens: resolved_max_out,
                temperature: temp,
                top_p,
                top_k,
                capabilities: caps,
                reasoning_effort: entry.and_then(|e| e.reasoning_effort.clone()),
                prompt_cache_key: Some(format!("nola-v2-{}", conn.id)),
            });
        }
    }

    // Fallback to environment variables for quick standalone CLI usage
    if let (Ok(endpoint), Ok(model)) = (
        std::env::var("NOLA_LLM_ENDPOINT"),
        std::env::var("NOLA_LLM_MODEL"),
    ) {
        let protocol = std::env::var("NOLA_LLM_PROTOCOL")
            .ok()
            .and_then(|s| ModelProtocol::parse(&s))
            .unwrap_or(ModelProtocol::OpenAiChat);
        let resolved_ctx = crate::model_catalog::resolve_model_context_window(
            std::env::var("NOLA_LLM_CONTEXT_WINDOW")
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok()),
            &endpoint,
            &model,
            cfg.network_policy.as_deref() != Some("deny"),
        );
        return Ok(ModelRouteConfig {
            connection_id: "env".into(),
            endpoint,
            protocol,
            model,
            api_key: std::env::var("NOLA_API_KEY")
                .or_else(|_| std::env::var("OPENAI_API_KEY"))
                .unwrap_or_default(),
            context_window: resolved_ctx,
            compact_threshold_tokens: std::env::var("NOLA_LLM_COMPACT_THRESHOLD_TOKENS")
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .filter(|&v| v >= 1_024),
            max_output_tokens: None,
            temperature: None,
            top_p: None,
            top_k: None,
            capabilities: ModelCapabilities::default(),
            reasoning_effort: None,
            prompt_cache_key: Some("nola-v2-env".into()),
        });
    }

    Err("no model configured. Run `nola config edit` to set a connection and default model, then retry. Nola reads the file on startup. You can also set NOLA_LLM_ENDPOINT and NOLA_LLM_MODEL.".into())
}

fn resolve_api_key(conn: &ConnectionConfig) -> String {
    if let Some(env_name) = &conn.api_key_env {
        if let Ok(val) = std::env::var(env_name) {
            if !val.trim().is_empty() {
                return val;
            }
        }
    }
    if let Some(raw) = &conn.api_key {
        if let Some(env_name) = raw.strip_prefix("env:") {
            // NEVER return literal `"env:VAR_NAME"` as a bearer token when unset!
            return std::env::var(env_name.trim()).unwrap_or_default();
        }
        if !raw.trim().is_empty() {
            return raw.clone();
        }
    }
    std::env::var("NOLA_BENCHMARK_TOKEN")
        .or_else(|_| std::env::var("OPENAI_API_KEY"))
        .unwrap_or_default()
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
             - Workspace switching: If the user asks you to work on a local repository or folder outside the current workspace root (or asks you to switch/set the workspace), call `set_workspace` with that directory path (it requests user approval in cautious mode and takes effect immediately in this turn) instead of telling the user to manually reconfigure the app.\n\
             - Inspect files before editing; make surgical, verified changes when working on a codebase or files.\n\
             - Use tool_search when you need specialized deferred tools (browser, spawn_agent, task_control, list_experts, delegate_expert, code_exec, lsp_diagnostics, skills, memory, goals, rooms, MCP).\n\
             - Web & browser tasks: Always use the `browser` tool for web/browser tasks (you can call `navigate` directly without calling `start` first — Nola auto-uses the connected Chrome extension with a 'Nola' Tab Group or auto-launches its dedicated Chromium CDP debugging browser, and both work in the background without window focus). Never fall back to `computer` (Accessibility) for web pages or browsers.\n\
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
