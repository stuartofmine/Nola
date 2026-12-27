// SPDX-License-Identifier: AGPL-3.0-only
//! Unified external model configuration import (JSONC / TOML parsing, credential lookup,
//! and candidate extraction shared across CLI and macOS bridge).

use crate::json_args::JsonValueExt;
use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{json, Value};

use crate::config::{read_config_file_safe, strip_jsonc};
use nola_types::new_id;

#[derive(Debug, Clone)]
pub(crate) struct ParsedImportModel {
    pub(crate) model_id: String,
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

fn extract_candidates_from_json(
    parsed: &Value,
    source: &str,
    cred_doc: Option<&Value>,
    include_credentials: bool,
    allow_environment: bool,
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
            let (api_key, _api_key_env) = resolve_import_secret(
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
                for mid in m_map.keys() {
                    models.push(ParsedImportModel {
                        model_id: mid.clone(),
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
            let cid = c.str_any(&["id"])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("imported");
            let base_url = c.str_any(&["endpoint", "base_url", "baseURL"])
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let proto_raw = c.str_any(&["protocol"]).or_else(|| {
                c.arr_any(&["protocols"])
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
            });
            let wire_proto = infer_wire_protocol(proto_raw, &base_url, "chat_completions");
            let raw_key = c.str_any(&["api_key", "apiKey"]);
            let env_key = c.str_any(&["api_key_env"]);
            let (api_key, _api_key_env) = resolve_import_secret(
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
                let entry = models_by_prov.entry(prov.to_string()).or_default();
                if !entry.iter().any(|m| m.model_id == mid) {
                    entry.push(ParsedImportModel {
                        model_id: mid.to_string(),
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
        let default_proto = if src_lower == "codex" {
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
        let (api_key, _api_key_env) = resolve_import_secret(
            kv_str(kv, &["api_key", "apiKey"]),
            kv_str(kv, &["env_key", "api_key_env"]),
            cred_doc,
            prov_id,
            include_credentials,
            allow_environment,
        );
        let mut models = models_by_prov.remove(prov_id).unwrap_or_default();
        if let Some(mid) = kv_str(kv, &["model"]) {
            if !models.iter().any(|m| m.model_id == mid) {
                models.push(ParsedImportModel {
                    model_id: mid.to_string(),
                });
            }
        }
        if root_provider.as_deref() == Some(prov_id) {
            if let Some(ref mid) = root_model {
                if !models.iter().any(|m| m.model_id == *mid) {
                    models.push(ParsedImportModel {
                        model_id: mid.clone(),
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
        let conn_id = format!("{src_lower}-{prov_id}");
        candidates.push(ParsedImportCandidate {
            id: conn_id,
            display_name: kv_str(kv, &["name"]).unwrap_or(prov_id).to_string(),
            base_url,
            protocol: wire_proto,
            source: source.to_string(),
            models,
            api_key,
            issue,
        });
    }

    // Codex top-level fallback (CLI mode)
    if candidates.is_empty()
        && src_lower == "codex"
        && (root_model.is_some() || root_provider.is_some())
    {
        let prov_name = root_provider.unwrap_or_else(|| "openai".to_string());
        let (api_key, _api_key_env) = resolve_import_secret(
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
            .map(|mid| ParsedImportModel { model_id: mid })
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
            issue,
        });
    }

    candidates
}

fn parse_candidates(
    source: &str,
    raw: &str,
    credential_raw: Option<&str>,
    include_credentials: bool,
    allow_environment: bool,
) -> Result<Vec<ParsedImportCandidate>, String> {
    let cred_doc = credential_raw.and_then(load_credential_doc);

    if let Ok(parsed) = serde_json::from_str::<Value>(&strip_jsonc(raw)) {
        return Ok(extract_candidates_from_json(
            &parsed,
            source,
            cred_doc.as_ref(),
            include_credentials,
            allow_environment,
        ));
    }

    let tables = parse_simple_toml(raw, false)?;
    Ok(extract_candidates_from_toml(
        source,
        &tables,
        cred_doc.as_ref(),
        include_credentials,
        allow_environment,
    ))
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
    let parsed = parse_candidates(
        src,
        &raw,
        credential_raw.as_deref(),
        include_credentials,
        allow_environment,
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
