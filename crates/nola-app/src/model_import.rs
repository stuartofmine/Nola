// SPDX-License-Identifier: Apache-2.0
//! Unified external model configuration import (JSONC / TOML parsing, credential lookup,
//! plan building, and commit logic shared across WebHost HTTP, CLI, and macOS bridge).

use crate::json_args::JsonValueExt;
use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::config::{
    load_active_config, read_config_file_safe, strip_jsonc,
};
use crate::web_api::infer_model_capabilities;
use std::sync::Mutex;
use nola_store::Store;
use nola_types::{new_id, now_ms};

#[derive(Debug, Clone)]
pub(crate) struct ParsedImportModel {
    pub(crate) model_id: String,
    pub(crate) display_name: String,
    pub(crate) protocol: String,
    pub(crate) context_window: Option<u64>,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedImportCandidate {
    pub(crate) id: String,
    pub(crate) display_name: String,
    pub(crate) base_url: String,
    pub(crate) protocol: String,
    pub(crate) source: String,
    pub(crate) models: Vec<ParsedImportModel>,
    pub(crate) api_key: Option<String>,
    pub(crate) api_key_env: Option<String>,
    pub(crate) issue: Option<String>,
}

#[derive(Clone)]
pub(crate) struct ExtractedImportCandidate {
    pub(crate) candidate_id: String,
    pub(crate) connection_id: String,
    pub(crate) display_name: String,
    pub(crate) source: String,
    pub(crate) endpoint: String,
    pub(crate) protocol: String,
    pub(crate) models: Vec<String>,
    pub(crate) secret: Option<String>,
    pub(crate) credential_status: String,
    pub(crate) issue: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImportParseMode {
    /// Web HTTP import: skips entries missing base_url, preserves raw TOML provider ids,
    /// errors on empty result or invalid TOML syntax.
    Web,
    /// CLI / macOS bridge import: keeps entries missing base_url with `issue`, prefixes TOML
    /// provider ids with `{source}-`, detects Codex subscription-only auth and top-level fallback.
    Cli,
}

fn strip_toml_inline_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_double => escaped = true,
            '"' if !in_single => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn unquote_toml_string(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        serde_json::from_str::<String>(trimmed).unwrap_or_else(|_| {
            trimmed[1..trimmed.len() - 1]
                .replace("\\\"", "\"")
                .replace("\\\\", "\\")
                .replace("\\n", "\n")
                .replace("\\t", "\t")
        })
    } else if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn parse_simple_toml(
    raw: &str,
    strict: bool,
) -> Result<BTreeMap<String, BTreeMap<String, Value>>, String> {
    let mut sections: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    let mut current_section = String::new();
    for (line_no, raw_line) in raw.lines().enumerate() {
        let line = strip_toml_inline_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let inner = line.trim_start_matches('[').trim_end_matches(']').trim();
            if inner.is_empty() {
                if strict {
                    return Err(format!("empty TOML table header at line {}", line_no + 1));
                }
                continue;
            }
            current_section = inner
                .split('.')
                .map(|seg| unquote_toml_string(seg.trim()))
                .collect::<Vec<_>>()
                .join(".");
            sections.entry(current_section.clone()).or_default();
            continue;
        }
        if let Some((k_raw, v_raw)) = line.split_once('=') {
            let key = unquote_toml_string(k_raw.trim());
            if key.is_empty() {
                continue;
            }
            let v_str = v_raw.trim();
            let val = if (v_str.starts_with('"') && v_str.ends_with('"') && v_str.len() >= 2)
                || (v_str.starts_with('\'') && v_str.ends_with('\'') && v_str.len() >= 2)
            {
                Value::String(unquote_toml_string(v_str))
            } else if v_str == "true" {
                Value::Bool(true)
            } else if v_str == "false" {
                Value::Bool(false)
            } else if v_str.starts_with('[') && v_str.ends_with(']') {
                serde_json::from_str::<Value>(v_str).unwrap_or_else(|_| {
                    let inner = &v_str[1..v_str.len() - 1];
                    Value::Array(
                        inner
                            .split(',')
                            .map(unquote_toml_string)
                            .filter(|s| !s.is_empty())
                            .map(Value::String)
                            .collect(),
                    )
                })
            } else if let Ok(n) = v_str.parse::<i64>() {
                json!(n)
            } else if let Ok(f) = v_str.parse::<f64>() {
                json!(f)
            } else {
                Value::String(v_str.to_string())
            };
            sections
                .entry(current_section.clone())
                .or_default()
                .insert(key, val);
        } else if strict && !line.starts_with(']') {
            return Err(format!("invalid TOML syntax at line {}", line_no + 1));
        }
    }
    Ok(sections)
}

fn load_credential_doc(raw: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(&strip_jsonc(raw)) {
        return Some(v);
    }
    let toml_map = parse_simple_toml(raw, false).ok()?;
    let mut flat = serde_json::Map::new();
    for (sec, kvs) in toml_map {
        if sec.is_empty() {
            for (k, v) in kvs {
                flat.insert(k, v);
            }
        } else {
            flat.insert(sec, Value::Object(kvs.into_iter().collect()));
        }
    }
    Some(Value::Object(flat))
}

fn lookup_credential_in_doc(cred_doc: &Value, keys: &[&str]) -> Option<String> {
    let obj = cred_doc.as_object()?;
    for key in keys {
        if let Some(v) = obj.get(*key) {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                return Some(s.to_string());
            }
            if let Some(sub) = v.as_object() {
                for field in ["key", "apiKey", "api_key", "token", "access", "access_token"] {
                    if let Some(s) = sub
                        .get(field)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        return Some(s.to_string());
                    }
                }
            }
        }
    }
    None
}

fn read_env_non_empty(var: &str) -> Option<String> {
    std::env::var(var)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn resolve_import_secret(
    raw_val: Option<&str>,
    env_key: Option<&str>,
    cred_doc: Option<&Value>,
    prov_id: &str,
    include_credentials: bool,
    allow_environment: bool,
) -> (Option<String>, Option<String>) {
    if !include_credentials {
        return (None, None);
    }
    if let Some(raw) = raw_val.map(str::trim).filter(|s| !s.is_empty()) {
        // Handle `{env:VAR}`, `env:VAR`, `$VAR`, `${VAR}`
        let env_ref = raw
            .strip_prefix("{env:")
            .and_then(|s| s.strip_suffix('}'))
            .or_else(|| raw.strip_prefix("env:"))
            .or_else(|| {
                raw.strip_prefix('$')
                    .map(|s| s.trim_matches(|c| c == '{' || c == '}'))
                    .filter(|name| {
                        !name.is_empty()
                            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                    })
            });
        if let Some(var_name) = env_ref.map(str::trim).filter(|s| !s.is_empty()) {
            return if allow_environment {
                (read_env_non_empty(var_name), Some(var_name.to_string()))
            } else {
                (None, None)
            };
        }
        return (Some(raw.to_string()), None);
    }
    if let Some(ek) = env_key.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = cred_doc.and_then(|cd| lookup_credential_in_doc(cd, &[ek])) {
            return (Some(found), Some(ek.to_string()));
        }
        if allow_environment {
            if let Some(val) = read_env_non_empty(ek) {
                return (Some(val), Some(ek.to_string()));
            }
        }
    }
    if let Some(cd) = cred_doc {
        let lower = prov_id.to_ascii_lowercase();
        let upper_key = format!("{}_API_KEY", prov_id.to_ascii_uppercase());
        if let Some(found) =
            lookup_credential_in_doc(cd, &[prov_id, &lower, &upper_key, "OPENAI_API_KEY"])
        {
            return (Some(found), None);
        }
    }
    (None, None)
}

fn infer_wire_protocol(raw: Option<&str>, base_url: &str, default_proto: &str) -> String {
    let lower_raw = raw.unwrap_or("").trim().to_ascii_lowercase();
    let lower_url = base_url.to_ascii_lowercase();
    if lower_raw.contains("anthropic") || lower_url.contains("anthropic.com") {
        "anthropic".to_string()
    } else if lower_raw.contains("gemini")
        || lower_raw.contains("google")
        || lower_url.contains("generativelanguage.googleapis.com")
    {
        "gemini".to_string()
    } else if lower_raw == "responses"
        || lower_raw == "openai_responses"
        || lower_raw.contains("responses")
        || (lower_raw.contains("openai") && lower_raw.contains("@ai-sdk") && !lower_raw.contains("compatible"))
    {
        "responses".to_string()
    } else if !lower_raw.is_empty() && lower_raw == "chat_completions" {
        "chat_completions".to_string()
    } else {
        default_proto.to_string()
    }
}

fn kv_str<'a>(kv: &'a BTreeMap<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for k in keys {
        if let Some(s) = kv.get(*k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
            return Some(s);
        }
    }
    None
}

fn kv_u64(kv: &BTreeMap<String, Value>, keys: &[&str]) -> Option<u64> {
    for k in keys {
        if let Some(v) = kv.get(*k) {
            if let Some(n) = v.as_u64() {
                return Some(n);
            }
            if let Some(n) = v.as_str().and_then(|s| s.trim().parse::<u64>().ok()) {
                return Some(n);
            }
        }
    }
    None
}

fn extract_candidates_from_json(
    parsed: &Value,
    source: &str,
    cred_doc: Option<&Value>,
    include_credentials: bool,
    allow_environment: bool,
    mode: ImportParseMode,
) -> Vec<ParsedImportCandidate> {
    let mut candidates = Vec::new();
    // OpenCode format: { "provider": { "<id>": { options: { baseURL, apiKey }, models: {...} } } }
    if let Some(providers) = parsed.get("provider").and_then(Value::as_object) {
        for (prov_id, prov_val) in providers {
            let base_url = prov_val
                .pointer("/options/baseURL")
                .or_else(|| prov_val.pointer("/options/base_url"))
                .or_else(|| prov_val.get("baseURL"))
                .or_else(|| prov_val.get("base_url"))
                .or_else(|| prov_val.get("endpoint"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            if base_url.is_empty() && mode == ImportParseMode::Web {
                continue;
            }
            let wire_proto = infer_wire_protocol(
                prov_val.str_any(&["protocol", "npm"]),
                &base_url,
                "chat_completions",
            );
            let raw_key = prov_val
                .pointer("/options/apiKey")
                .or_else(|| prov_val.pointer("/options/api_key"))
                .or_else(|| prov_val.get("apiKey"))
                .or_else(|| prov_val.get("api_key"))
                .and_then(Value::as_str);
            let (api_key, api_key_env) = resolve_import_secret(
                raw_key,
                None,
                cred_doc,
                prov_id,
                include_credentials,
                allow_environment,
            );
            let display_name = prov_val.str_any(&["name"])
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(prov_id)
                .to_string();
            let mut models = Vec::new();
            if let Some(m_map) = prov_val.get("models").and_then(Value::as_object) {
                for (mid, mval) in m_map {
                    let m_display = mval.str_any(&["name"])
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(mid)
                        .to_string();
                    let ctx = mval
                        .pointer("/limit/context")
                        .or_else(|| mval.get("context_window"))
                        .and_then(Value::as_u64);
                    models.push(ParsedImportModel {
                        model_id: mid.clone(),
                        display_name: m_display,
                        protocol: wire_proto.clone(),
                        context_window: ctx,
                    });
                }
            } else if let Some(m_arr) = prov_val.arr_any(&["models"]) {
                for item in m_arr {
                    if let Some(mid) = item
                        .as_str()
                        .or_else(|| item.str_any(&["id"]))
                        .or_else(|| item.str_any(&["model_id"]))
                    {
                        models.push(ParsedImportModel {
                            model_id: mid.to_string(),
                            display_name: mid.to_string(),
                            protocol: wire_proto.clone(),
                            context_window: item.u64_any(&["context_window"]),
                        });
                    }
                }
            }
            let issue = base_url.is_empty().then(|| "Missing base URL".to_string());
            candidates.push(ParsedImportCandidate {
                id: prov_id.clone(),
                display_name,
                base_url,
                protocol: wire_proto,
                source: source.to_string(),
                models,
                api_key,
                api_key_env,
                issue,
            });
        }
    }
    // Nola format: { "llm": { "connections": [...] } } or { "connections": [...] }
    let nola_conns = parsed
        .pointer("/llm/connections")
        .or_else(|| parsed.get("connections"))
        .and_then(Value::as_array);
    if let Some(conns) = nola_conns {
        for c in conns {
            let cid = match c.str_any(&["id"])
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                Some(id) => id,
                None if mode == ImportParseMode::Web => continue,
                None => "imported",
            };
            let base_url = c.str_any(&["endpoint", "base_url", "baseURL"])
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            if base_url.is_empty() && mode == ImportParseMode::Web {
                continue;
            }
            let proto_raw = c.str_any(&["protocol"]).or_else(|| {
                c.arr_any(&["protocols"])
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
            });
            let wire_proto = infer_wire_protocol(proto_raw, &base_url, "chat_completions");
            let raw_key = c.str_any(&["api_key", "apiKey"]);
            let env_key = c.str_any(&["api_key_env"]);
            let (api_key, api_key_env) = resolve_import_secret(
                raw_key,
                env_key,
                cred_doc,
                cid,
                include_credentials,
                allow_environment,
            );
            let models = c.arr_any(&["models"])
                .map(|arr| {
                    arr.iter()
                        .filter_map(|m| {
                            let mid = m
                                .as_str()
                                .or_else(|| m.str_any(&["id"]))
                                .or_else(|| m.str_any(&["model_id"]))?;
                            Some(ParsedImportModel {
                                model_id: mid.to_string(),
                                display_name: m.str_any(&["display_name"])
                                    .unwrap_or(mid)
                                    .to_string(),
                                protocol: wire_proto.clone(),
                                context_window: m.u64_any(&["context_window"]),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            let issue = base_url.is_empty().then(|| "Missing base URL".to_string());
            candidates.push(ParsedImportCandidate {
                id: cid.to_string(),
                display_name: c.str_any(&["name", "display_name"])
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(cid)
                    .to_string(),
                base_url,
                protocol: wire_proto,
                source: if source.is_empty() {
                    "nola".to_string()
                } else {
                    source.to_string()
                },
                models,
                api_key,
                api_key_env,
                issue,
            });
        }
    }
    candidates
}

fn extract_candidates_from_toml(
    source: &str,
    tables: &BTreeMap<String, BTreeMap<String, Value>>,
    cred_doc: Option<&Value>,
    include_credentials: bool,
    allow_environment: bool,
    mode: ImportParseMode,
) -> Vec<ParsedImportCandidate> {
    let mut candidates = Vec::new();
    let src_lower = source.trim().to_ascii_lowercase();
    let root = tables.get("");
    let root_model = root
        .and_then(|m| kv_str(m, &["model"]))
        .map(ToString::to_string);
    let root_provider = root
        .and_then(|m| kv_str(m, &["model_provider", "default_provider"]))
        .map(ToString::to_string);

    let has_codex_subscription_only = cred_doc.is_some_and(|cd| {
        let has_api_key = cd.str_any(&["OPENAI_API_KEY"])
            .is_some_and(|s| !s.trim().is_empty());
        let has_sub = cd.get("tokens").is_some_and(Value::is_object)
            || cd.str_any(&["auth_mode"]) == Some("chatgpt");
        !has_api_key && has_sub
    });

    // Kimi Code CLI: [models.<alias>] -> mapped by provider
    let mut models_by_prov: BTreeMap<String, Vec<ParsedImportModel>> = BTreeMap::new();
    for (section, kv) in tables {
        if let Some(alias) = section.strip_prefix("models.") {
            if let Some(prov) = kv_str(kv, &["provider"]) {
                let mid = kv_str(kv, &["model"]).unwrap_or(alias);
                let ctx = kv_u64(kv, &["max_context_size", "context_window"]);
                let entry = models_by_prov.entry(prov.to_string()).or_default();
                if !entry.iter().any(|m| m.model_id == mid) {
                    entry.push(ParsedImportModel {
                        model_id: mid.to_string(),
                        display_name: alias.to_string(),
                        protocol: "chat_completions".to_string(),
                        context_window: ctx,
                    });
                }
            }
        }
    }

    // Codex `[model_providers.<id>]` and Kimi Code CLI `[providers.<id>]`
    for (section, kv) in tables {
        let (is_codex_section, prov_id) = if let Some(id) = section.strip_prefix("model_providers.")
        {
            (true, id)
        } else if let Some(id) = section.strip_prefix("providers.") {
            (false, id)
        } else {
            continue;
        };
        if prov_id.is_empty() || prov_id.contains('.') {
            continue;
        }
        let base_url = kv_str(kv, &["base_url", "baseURL", "endpoint"])
            .unwrap_or("")
            .to_string();
        if base_url.is_empty() && mode == ImportParseMode::Web {
            continue;
        }
        let default_proto = if mode == ImportParseMode::Cli && src_lower == "codex" {
            "responses"
        } else {
            "chat_completions"
        };
        let proto_raw = if is_codex_section {
            kv_str(kv, &["wire_api", "protocol", "type"])
        } else {
            kv_str(kv, &["type", "protocol", "wire_api"])
        };
        let wire_proto = infer_wire_protocol(proto_raw, &base_url, default_proto);
        let (api_key, api_key_env) = resolve_import_secret(
            kv_str(kv, &["api_key", "apiKey"]),
            kv_str(kv, &["env_key", "api_key_env"]),
            cred_doc,
            prov_id,
            include_credentials,
            allow_environment,
        );
        let mut models = models_by_prov.remove(prov_id).unwrap_or_default();
        for m in &mut models {
            m.protocol = wire_proto.clone();
        }
        if let Some(mid) = kv_str(kv, &["model"]) {
            if !models.iter().any(|m| m.model_id == mid) {
                models.push(ParsedImportModel {
                    model_id: mid.to_string(),
                    display_name: mid.to_string(),
                    protocol: wire_proto.clone(),
                    context_window: None,
                });
            }
        }
        if root_provider.as_deref() == Some(prov_id) {
            if let Some(ref mid) = root_model {
                if !models.iter().any(|m| m.model_id == *mid) {
                    models.push(ParsedImportModel {
                        model_id: mid.clone(),
                        display_name: mid.clone(),
                        protocol: wire_proto.clone(),
                        context_window: None,
                    });
                }
            }
        }
        let issue = if base_url.is_empty() {
            Some("Missing base URL".to_string())
        } else if include_credentials && api_key.is_none() && has_codex_subscription_only {
            Some("subscription_credential_reuse_not_supported".to_string())
        } else {
            None
        };
        let conn_id = if mode == ImportParseMode::Cli {
            format!("{src_lower}-{prov_id}")
        } else {
            prov_id.to_string()
        };
        candidates.push(ParsedImportCandidate {
            id: conn_id,
            display_name: kv_str(kv, &["name"]).unwrap_or(prov_id).to_string(),
            base_url,
            protocol: wire_proto,
            source: source.to_string(),
            models,
            api_key,
            api_key_env,
            issue,
        });
    }

    // Codex top-level fallback (CLI mode)
    if mode == ImportParseMode::Cli
        && candidates.is_empty()
        && src_lower == "codex"
        && (root_model.is_some() || root_provider.is_some())
    {
        let prov_name = root_provider.unwrap_or_else(|| "openai".to_string());
        let (api_key, api_key_env) = resolve_import_secret(
            None,
            Some("OPENAI_API_KEY"),
            cred_doc,
            &prov_name,
            include_credentials,
            allow_environment,
        );
        let issue = if include_credentials && api_key.is_none() && has_codex_subscription_only {
            Some("subscription_credential_reuse_not_supported".to_string())
        } else {
            None
        };
        let models = root_model
            .into_iter()
            .map(|mid| ParsedImportModel {
                display_name: mid.clone(),
                model_id: mid,
                protocol: "responses".to_string(),
                context_window: None,
            })
            .collect();
        candidates.push(ParsedImportCandidate {
            id: format!("codex-{prov_name}"),
            display_name: if prov_name == "openai" {
                "OpenAI (Codex)".to_string()
            } else {
                prov_name
            },
            base_url: "https://api.openai.com/v1".to_string(),
            protocol: "responses".to_string(),
            source: source.to_string(),
            models,
            api_key,
            api_key_env,
            issue,
        });
    }

    candidates
}

fn parse_candidates_with_mode(
    source: &str,
    path_str: &str,
    raw: &str,
    credential_raw: Option<&str>,
    include_credentials: bool,
    allow_environment: bool,
    mode: ImportParseMode,
) -> Result<Vec<ParsedImportCandidate>, String> {
    let cred_doc = credential_raw.and_then(load_credential_doc);
    let is_toml_hint = mode == ImportParseMode::Web
        && (matches!(source, "codex" | "kimi_code")
            || path_str.to_ascii_lowercase().ends_with(".toml"));

    if !is_toml_hint {
        if let Ok(parsed) = serde_json::from_str::<Value>(&strip_jsonc(raw)) {
            let candidates = extract_candidates_from_json(
                &parsed,
                source,
                cred_doc.as_ref(),
                include_credentials,
                allow_environment,
                mode,
            );
            if mode == ImportParseMode::Cli || !candidates.is_empty() {
                return Ok(candidates);
            }
            return Err(
                "no supported providers or llm.connections found in JSON config".to_string(),
            );
        } else if mode == ImportParseMode::Web && !path_str.to_ascii_lowercase().ends_with(".toml")
        {
            if let Ok(tables) = parse_simple_toml(raw, true) {
                let toml_cands = extract_candidates_from_toml(
                    source,
                    &tables,
                    cred_doc.as_ref(),
                    include_credentials,
                    allow_environment,
                    mode,
                );
                if !toml_cands.is_empty() {
                    return Ok(toml_cands);
                }
            }
            return Err("failed to parse config file as JSON/JSONC or TOML".to_string());
        }
    }

    let tables = parse_simple_toml(raw, mode == ImportParseMode::Web)?;
    let candidates = extract_candidates_from_toml(
        source,
        &tables,
        cred_doc.as_ref(),
        include_credentials,
        allow_environment,
        mode,
    );
    if mode == ImportParseMode::Web && candidates.is_empty() {
        return Err(
            "no supported model_providers or providers tables found in TOML config".to_string(),
        );
    }
    Ok(candidates)
}

/// Web HTTP / unit-test entry point for parsing external model import configs.
pub(crate) fn parse_model_import_candidates(
    source: &str,
    path_str: &str,
    raw: &str,
    credential_raw: Option<&str>,
    include_credentials: bool,
    allow_environment: bool,
) -> Result<Vec<ParsedImportCandidate>, String> {
    parse_candidates_with_mode(
        source,
        path_str,
        raw,
        credential_raw,
        include_credentials,
        allow_environment,
        ImportParseMode::Web,
    )
}

/// CLI / macOS bridge entry point for extracting import candidates from a local file path.
pub(crate) fn extract_import_candidates_with_options(
    path_str: &str,
    src: &str,
    credential_path: Option<&str>,
    include_credentials: bool,
    allow_environment: bool,
) -> Result<Vec<ExtractedImportCandidate>, String> {
    let raw = read_config_file_safe(Path::new(path_str))?;
    let credential_raw = if include_credentials {
        if let Some(cp) = credential_path.filter(|s| !s.trim().is_empty()) {
            Some(read_config_file_safe(Path::new(cp))?)
        } else {
            None
        }
    } else {
        None
    };
    let parsed = parse_candidates_with_mode(
        src,
        path_str,
        &raw,
        credential_raw.as_deref(),
        include_credentials,
        allow_environment,
        ImportParseMode::Cli,
    )?;
    Ok(parsed
        .into_iter()
        .map(|c| {
            let credential_status = if !include_credentials {
                "not_requested".to_string()
            } else if c.api_key.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                "available".to_string()
            } else {
                "missing".to_string()
            };
            ExtractedImportCandidate {
                candidate_id: new_id(),
                connection_id: c.id,
                display_name: c.display_name,
                source: c.source,
                endpoint: c.base_url,
                protocol: crate::daemon::normalize_wire_protocol(&c.protocol),
                models: c.models.into_iter().map(|m| m.model_id).collect(),
                secret: if include_credentials { c.api_key } else { None },
                credential_status,
                issue: c.issue,
            }
        })
        .collect())
}

pub(crate) fn extract_import_candidates_from_path(
    path_str: &str,
    src: &str,
) -> Result<Vec<ExtractedImportCandidate>, String> {
    extract_import_candidates_with_options(path_str, src, None, true, true)
}

// Bound private previews to this WebHost instance. Only the returned copy is public.
#[derive(Default)]
pub(crate) struct ImportPlans(Mutex<BTreeMap<String, (i64, BTreeMap<String, Value>)>>);

/// Shared HTTP handler for `POST /api/model-import/plan`.
pub(crate) fn handle_web_model_import_plan(
    store: &Store,
    plans: &ImportPlans,
    body: &Value,
    is_sensitive_path: fn(&Path) -> bool,
) -> (u16, Value) {
    let plan_id = new_id();
    let expires_at_ms = now_ms().saturating_add(300_000);
    let source = body.str_any(&["source"])
        .unwrap_or("open_code");
    let path_str = body.str_any(&["path"])
        .unwrap_or("")
        .trim();
    let include_credentials = body.bool_any(&["include_credentials"])
        .unwrap_or(false);
    let allow_environment = body.bool_any(&["allow_environment"])
        .unwrap_or(false);
    let cred_path_str = body.str_any(&["credential_path"])
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if path_str.is_empty() {
        return (
            400,
            json!({"error": "import_path_required", "message": "import file path is required"}),
        );
    }
    let target_path = Path::new(path_str);
    if is_sensitive_path(target_path) {
        return (
            403,
            json!({"error": "forbidden_path", "message": "refusing to read sensitive local path"}),
        );
    }
    let raw = match read_config_file_safe(target_path) {
        Ok(content) => content,
        Err(e) => return (400, json!({"error": "invalid_import_file", "message": e})),
    };
    let credential_raw = if include_credentials {
        if let Some(cp) = cred_path_str {
            let cred_path = Path::new(cp);
            if is_sensitive_path(cred_path) {
                return (
                    403,
                    json!({"error": "forbidden_path", "message": "refusing to read sensitive credential path"}),
                );
            }
            match read_config_file_safe(cred_path) {
                Ok(c) => Some(c),
                Err(e) => {
                    return (
                        400,
                        json!({"error": "invalid_credential_file", "message": e}),
                    );
                }
            }
        } else {
            None
        }
    } else {
        None
    };

    let parsed_candidates = match parse_model_import_candidates(
        source,
        path_str,
        &raw,
        credential_raw.as_deref(),
        include_credentials,
        allow_environment,
    ) {
        Ok(list) => list,
        Err(e) => return (400, json!({"error": "import_parse_failed", "message": e})),
    };

    let cfg = load_active_config(store);
    let mut existing_conn_revs: BTreeMap<String, i64> = BTreeMap::new();
    for c in &cfg.llm.connections {
        existing_conn_revs.insert(c.id.clone(), 1);
    }
    let Ok(records) = store.list_module_records::<Value>("model_connection") else {
        return (500, json!({"error":"storage_error"}));
    };
    for rec in records {
        if let Some(cid) = rec.str_any(&["id"]) {
            let rev = rec.i64_any(&["revision"]).unwrap_or(1);
            existing_conn_revs.insert(cid.to_string(), rev);
        }
    }

    let mut candidates: Vec<Value> = Vec::new();
    let mut pending = BTreeMap::new();
    for cand in parsed_candidates {
        let candidate_id = format!("imp-{}", cand.id);
        let has_cred = cand.api_key.is_some() || cand.api_key_env.is_some();
        let credential_status = if !include_credentials {
            "not_requested"
        } else if has_cred {
            "available"
        } else {
            "unavailable"
        };
        let existing_revision = existing_conn_revs
            .get(&cand.id)
            .copied()
            .map(|r| json!(r))
            .unwrap_or(Value::Null);
        let models: Vec<Value> = cand
            .models
            .iter()
            .map(|m| {
                let caps = infer_model_capabilities(&m.model_id, None);
                let mut modalities = vec!["text".to_string()];
                if caps.image_input {
                    modalities.push("image".to_string());
                }
                json!({
                    "model_id": m.model_id,
                    "display_name": m.display_name,
                    "protocol": m.protocol,
                    "context_window": m.context_window,
                    "modalities": modalities,
                    "reasoning_levels": caps.supported_reasoning_levels
                })
            })
            .collect();
        let mut candidate = json!({
            "candidate_id": candidate_id,
            "connection": {
                "id": cand.id,
                "display_name": cand.display_name,
                "base_url": cand.base_url,
                "protocols": [cand.protocol],
                "source": cand.source,
                "source_id": Value::Null,
                "account_id": Value::Null,
                "enabled": true
            },
            "models": models,
            "credential_status": credential_status,
            "issue": Value::Null,
            "existing_revision": existing_revision
        });
        candidates.push(candidate.clone());
        candidate["api_key"] = json!(cand.api_key);
        candidate["api_key_env"] = json!(cand.api_key_env);
        if pending.insert(candidate_id, candidate).is_some() {
            return (400, json!({"error":"import_parse_failed"}));
        }
    }
    let mut cache = plans.0.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|_, (expires, _)| *expires > now_ms());
    if cache.len() >= 32 { return (429, json!({"error":"rate_limited"})); }
    cache.insert(plan_id.clone(), (expires_at_ms, pending));
    (200, json!({"plan_id":plan_id,"expires_at_ms":expires_at_ms,"candidates":candidates}))
}

pub(crate) fn handle_web_model_import_commit(
    store: &Store, plans: &ImportPlans, body: &Value, on_imported: fn(&Store),
) -> (u16, Value) {
    let id = body.str_or(&["plan_id"], "");
    let plan = plans.0.lock().unwrap_or_else(|e| e.into_inner()).remove(id);
    let Some((expires, mut candidates)) = plan else {
        return (404, json!({"error":"import_plan_not_found"}));
    };
    if now_ms() >= expires { return (400, json!({"error":"import_plan_expired"})); }
    let mut results = Vec::new();
    let mut imported = false;
    for sel in body.arr_any(&["selections"]).into_iter().flatten() {
        let cid = sel.str_or(&["candidate_id"], "");
        let Some(mut candidate) = candidates.remove(cid) else {
            results.push(json!({"candidate_id":cid,"connection_id":null,"status":"skipped","error":"candidate_not_found"}));
            continue;
        };
        let mut input = candidate["connection"].take();
        if let Some(name) = sel.str_non_empty(&["display_name"]) { input["display_name"] = json!(name); }
        input["provider"] = input["source"].clone();
        input.as_object_mut().unwrap().remove("account_id");
        let conn_id = input["id"].clone();
        candidate["input"] = input;
        candidate["update_existing"] = json!(sel["update_existing"] == true);
        candidate["enable_models"] = json!(sel["enable_models"] == true);
        let (status, error) = match crate::model_control::connections::save_import(store, &candidate) {
            Ok(_) => { imported = true; ("imported", Value::Null) }
            Err(("already_exists", _)) => ("skipped", json!("connection_already_exists")),
            Err((code, _)) => ("failed", json!(code)),
        };
        results.push(json!({"candidate_id":cid,"connection_id":conn_id,"status":status,"error":error}));
    }
    if imported { on_imported(store); }
    (200, Value::Array(results))
}
