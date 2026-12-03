// SPDX-License-Identifier: Apache-2.0
//! Model import configuration parsers (JSONC / TOML / provider credentials).

use std::collections::BTreeMap;

use serde_json::Value;

#[derive(Debug, Clone)]
pub(super) struct ParsedImportModel {
    pub(super) model_id: String,
    pub(super) display_name: String,
    pub(super) protocol: String,
    pub(super) context_window: Option<u64>,
}

#[derive(Debug, Clone)]
pub(super) struct ParsedImportCandidate {
    pub(super) id: String,
    pub(super) display_name: String,
    pub(super) base_url: String,
    pub(super) protocol: String,
    pub(super) source: String,
    pub(super) models: Vec<ParsedImportModel>,
    pub(super) api_key: Option<String>,
    pub(super) api_key_env: Option<String>,
}

fn strip_jsonc_comments_and_trailing_commas(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut no_comments = String::with_capacity(raw.len());
    let mut i = 0;
    let mut in_string = false;
    let mut escaped = false;
    while i < bytes.len() {
        let ch = bytes[i] as char;
        if in_string {
            no_comments.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            no_comments.push(ch);
            i += 1;
            continue;
        }
        if ch == '/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if ch == '/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        no_comments.push(ch);
        i += 1;
    }

    // Remove trailing commas before '}' or ']'
    let chars: Vec<char> = no_comments.chars().collect();
    let mut out = String::with_capacity(no_comments.len());
    let mut idx = 0;
    in_string = false;
    escaped = false;
    while idx < chars.len() {
        let ch = chars[idx];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            idx += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            idx += 1;
            continue;
        }
        if ch == ',' {
            let mut look = idx + 1;
            while look < chars.len() && chars[look].is_whitespace() {
                look += 1;
            }
            if look < chars.len() && matches!(chars[look], '}' | ']') {
                idx += 1;
                continue;
            }
        }
        out.push(ch);
        idx += 1;
    }
    out
}

fn unquote_toml_string(val: &str) -> String {
    let trimmed = val.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        inner
            .replace("\\\"", "\"")
            .replace("\\\\", "\\")
            .replace("\\n", "\n")
            .replace("\\t", "\t")
    } else if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        trimmed[1..trimmed.len() - 1].to_string()
    } else {
        trimmed.to_string()
    }
}

fn strip_toml_inline_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
        } else if in_single {
            if ch == '\'' {
                in_single = false;
            }
        } else if ch == '"' {
            in_double = true;
        } else if ch == '\'' {
            in_single = true;
        } else if ch == '#' {
            return &line[..idx];
        }
    }
    line
}

fn parse_simple_toml_tables(
    raw: &str,
) -> Result<BTreeMap<String, BTreeMap<String, String>>, String> {
    let mut tables: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut current_section = String::new();
    for (line_no, raw_line) in raw.lines().enumerate() {
        let cleaned = strip_toml_inline_comment(raw_line).trim();
        if cleaned.is_empty() {
            continue;
        }
        if cleaned.starts_with('[') && cleaned.ends_with(']') {
            let header = cleaned.trim_start_matches('[').trim_end_matches(']').trim();
            if header.is_empty() {
                return Err(format!("empty TOML table header at line {}", line_no + 1));
            }
            // Strip quotes on dotted path segments like [providers."my-prov"]
            let normalized: String = header
                .split('.')
                .map(|seg| unquote_toml_string(seg.trim()))
                .collect::<Vec<_>>()
                .join(".");
            current_section = normalized;
            tables.entry(current_section.clone()).or_default();
            continue;
        }
        if let Some((k, v)) = cleaned.split_once('=') {
            let key = unquote_toml_string(k.trim());
            let val = unquote_toml_string(v.trim());
            if !key.is_empty() {
                tables
                    .entry(current_section.clone())
                    .or_default()
                    .insert(key, val);
            }
        } else if !cleaned.starts_with(']') {
            return Err(format!("invalid TOML syntax at line {}", line_no + 1));
        }
    }
    Ok(tables)
}

fn resolve_import_secret(
    raw_val: Option<&str>,
    env_key: Option<&str>,
    cred_map: &BTreeMap<String, String>,
    prov_id: &str,
    include_credentials: bool,
    allow_environment: bool,
) -> (Option<String>, Option<String>) {
    if !include_credentials {
        return (None, None);
    }
    if let Some(raw) = raw_val.map(str::trim).filter(|s| !s.is_empty()) {
        // Handle OpenCode `{env:VAR}` or Nola `env:VAR`
        let env_ref = raw
            .strip_prefix("{env:")
            .and_then(|s| s.strip_suffix('}'))
            .or_else(|| raw.strip_prefix("env:"));
        if let Some(var_name) = env_ref.map(str::trim).filter(|s| !s.is_empty()) {
            if allow_environment {
                let resolved = std::env::var(var_name)
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty());
                return (resolved, Some(var_name.to_string()));
            }
            return (None, None);
        }
        return (Some(raw.to_string()), None);
    }
    if let Some(ek) = env_key.map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(found) = cred_map.get(ek) {
            return (Some(found.clone()), Some(ek.to_string()));
        }
        if allow_environment {
            if let Ok(val) = std::env::var(ek) {
                let trimmed = val.trim().to_string();
                if !trimmed.is_empty() {
                    return (Some(trimmed), Some(ek.to_string()));
                }
            }
        }
    }
    if let Some(found) = cred_map
        .get(prov_id)
        .or_else(|| cred_map.get(&prov_id.to_ascii_lowercase()))
        .or_else(|| cred_map.get(&format!("{}_API_KEY", prov_id.to_ascii_uppercase())))
        .or_else(|| cred_map.get("OPENAI_API_KEY"))
    {
        return (Some(found.clone()), None);
    }
    (None, None)
}

fn load_credential_file_map(raw: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let cleaned = strip_jsonc_comments_and_trailing_commas(raw);
    if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&cleaned) {
        for (k, v) in map {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                out.insert(k, s.to_string());
            } else if let Some(obj) = v.as_object() {
                if let Some(secret) = obj
                    .get("key")
                    .or_else(|| obj.get("apiKey"))
                    .or_else(|| obj.get("api_key"))
                    .or_else(|| obj.get("token"))
                    .or_else(|| obj.get("access"))
                    .and_then(|x| x.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.insert(k, secret.to_string());
                }
            }
        }
    }
    out
}

fn infer_import_wire_protocol(raw: Option<&str>, base_url: &str) -> String {
    let lower_raw = raw.unwrap_or("").trim().to_ascii_lowercase();
    let lower_url = base_url.to_ascii_lowercase();
    if lower_raw.contains("anthropic") || lower_url.contains("anthropic.com") {
        "anthropic".to_string()
    } else if lower_raw.contains("gemini")
        || lower_raw.contains("google")
        || lower_url.contains("generativelanguage.googleapis.com")
    {
        "gemini".to_string()
    } else if lower_raw == "responses" || lower_raw == "openai_responses" {
        "responses".to_string()
    } else {
        "chat_completions".to_string()
    }
}

pub(super) fn parse_model_import_candidates(
    source: &str,
    path_str: &str,
    raw: &str,
    credential_raw: Option<&str>,
    include_credentials: bool,
    allow_environment: bool,
) -> Result<Vec<ParsedImportCandidate>, String> {
    let cred_map = credential_raw
        .map(load_credential_file_map)
        .unwrap_or_default();
    let is_toml_hint =
        matches!(source, "codex" | "kimi_code") || path_str.to_ascii_lowercase().ends_with(".toml");

    // 1. Try JSON / JSONC when not explicitly TOML (or as fallback)
    let cleaned_json = strip_jsonc_comments_and_trailing_commas(raw);
    if !is_toml_hint {
        if let Ok(parsed) = serde_json::from_str::<Value>(&cleaned_json) {
            let mut candidates = Vec::new();
            // OpenCode format: { "provider": { "<id>": { options: { baseURL, apiKey }, models: {...} } } }
            if let Some(providers) = parsed.get("provider").and_then(|v| v.as_object()) {
                for (prov_id, prov_val) in providers {
                    let base_url = prov_val
                        .pointer("/options/baseURL")
                        .or_else(|| prov_val.get("baseURL"))
                        .or_else(|| prov_val.get("base_url"))
                        .or_else(|| prov_val.get("endpoint"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    if base_url.is_empty() {
                        continue;
                    }
                    let wire_proto = infer_import_wire_protocol(
                        prov_val
                            .get("protocol")
                            .or_else(|| prov_val.get("npm"))
                            .and_then(|v| v.as_str()),
                        &base_url,
                    );
                    let raw_key = prov_val
                        .pointer("/options/apiKey")
                        .or_else(|| prov_val.get("apiKey"))
                        .or_else(|| prov_val.get("api_key"))
                        .and_then(|v| v.as_str());
                    let (api_key, api_key_env) = resolve_import_secret(
                        raw_key,
                        None,
                        &cred_map,
                        prov_id,
                        include_credentials,
                        allow_environment,
                    );
                    let display_name = prov_val
                        .get("name")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or(prov_id)
                        .to_string();
                    let mut models = Vec::new();
                    if let Some(m_map) = prov_val.get("models").and_then(|v| v.as_object()) {
                        for (mid, mval) in m_map {
                            let m_display = mval
                                .get("name")
                                .and_then(|v| v.as_str())
                                .filter(|s| !s.trim().is_empty())
                                .unwrap_or(mid)
                                .to_string();
                            let ctx = mval
                                .pointer("/limit/context")
                                .or_else(|| mval.get("context_window"))
                                .and_then(|v| v.as_u64());
                            models.push(ParsedImportModel {
                                model_id: mid.clone(),
                                display_name: m_display,
                                protocol: wire_proto.clone(),
                                context_window: ctx,
                            });
                        }
                    } else if let Some(m_arr) = prov_val.get("models").and_then(|v| v.as_array()) {
                        for item in m_arr {
                            if let Some(mid) = item
                                .as_str()
                                .or_else(|| item.get("id").and_then(|v| v.as_str()))
                                .or_else(|| item.get("model_id").and_then(|v| v.as_str()))
                            {
                                models.push(ParsedImportModel {
                                    model_id: mid.to_string(),
                                    display_name: mid.to_string(),
                                    protocol: wire_proto.clone(),
                                    context_window: item
                                        .get("context_window")
                                        .and_then(|v| v.as_u64()),
                                });
                            }
                        }
                    }
                    candidates.push(ParsedImportCandidate {
                        id: prov_id.clone(),
                        display_name,
                        base_url,
                        protocol: wire_proto,
                        source: source.to_string(),
                        models,
                        api_key,
                        api_key_env,
                    });
                }
            }
            // Nola format: { "llm": { "connections": [...] } } or { "connections": [...] }
            let nola_conns = parsed
                .pointer("/llm/connections")
                .or_else(|| parsed.get("connections"))
                .and_then(|v| v.as_array());
            if let Some(conns) = nola_conns {
                for c in conns {
                    let Some(cid) = c
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let base_url = c
                        .get("endpoint")
                        .or_else(|| c.get("base_url"))
                        .or_else(|| c.get("baseURL"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .unwrap_or("")
                        .to_string();
                    if base_url.is_empty() {
                        continue;
                    }
                    let wire_proto = infer_import_wire_protocol(
                        c.get("protocol").and_then(|v| v.as_str()),
                        &base_url,
                    );
                    let raw_key = c
                        .get("api_key")
                        .or_else(|| c.get("apiKey"))
                        .and_then(|v| v.as_str());
                    let env_key = c.get("api_key_env").and_then(|v| v.as_str());
                    let (api_key, api_key_env) = resolve_import_secret(
                        raw_key,
                        env_key,
                        &cred_map,
                        cid,
                        include_credentials,
                        allow_environment,
                    );
                    let models = c
                        .get("models")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|m| {
                                    let mid = m
                                        .as_str()
                                        .or_else(|| m.get("id").and_then(|v| v.as_str()))
                                        .or_else(|| m.get("model_id").and_then(|v| v.as_str()))?;
                                    Some(ParsedImportModel {
                                        model_id: mid.to_string(),
                                        display_name: m
                                            .get("display_name")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or(mid)
                                            .to_string(),
                                        protocol: wire_proto.clone(),
                                        context_window: m
                                            .get("context_window")
                                            .and_then(|v| v.as_u64()),
                                    })
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    candidates.push(ParsedImportCandidate {
                        id: cid.to_string(),
                        display_name: c
                            .get("display_name")
                            .and_then(|v| v.as_str())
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
                    });
                }
            }
            if !candidates.is_empty() {
                return Ok(candidates);
            }
            return Err(
                "no supported providers or llm.connections found in JSON config".to_string(),
            );
        } else if !path_str.to_ascii_lowercase().ends_with(".toml") {
            // Try TOML as fallback if JSON failed
            if let Ok(tables) = parse_simple_toml_tables(raw) {
                let toml_cands = extract_candidates_from_toml(
                    source,
                    &tables,
                    &cred_map,
                    include_credentials,
                    allow_environment,
                );
                if !toml_cands.is_empty() {
                    return Ok(toml_cands);
                }
            }
            return Err("failed to parse config file as JSON/JSONC or TOML".to_string());
        }
    }

    // 2. TOML parsing (Codex config.toml & Kimi Code CLI config.toml)
    let tables = parse_simple_toml_tables(raw)?;
    let candidates = extract_candidates_from_toml(
        source,
        &tables,
        &cred_map,
        include_credentials,
        allow_environment,
    );
    if candidates.is_empty() {
        return Err(
            "no supported model_providers or providers tables found in TOML config".to_string(),
        );
    }
    Ok(candidates)
}

fn extract_candidates_from_toml(
    source: &str,
    tables: &BTreeMap<String, BTreeMap<String, String>>,
    cred_map: &BTreeMap<String, String>,
    include_credentials: bool,
    allow_environment: bool,
) -> Vec<ParsedImportCandidate> {
    let mut candidates = Vec::new();
    let root = tables.get("");
    let root_model = root.and_then(|m| m.get("model")).cloned();
    let root_provider = root.and_then(|m| m.get("model_provider")).cloned();

    // Codex: [model_providers.<id>]
    for (section, kv) in tables {
        if let Some(prov_id) = section.strip_prefix("model_providers.") {
            let base_url = kv
                .get("base_url")
                .or_else(|| kv.get("baseURL"))
                .cloned()
                .unwrap_or_default();
            if base_url.is_empty() {
                continue;
            }
            let wire_proto = infer_import_wire_protocol(
                kv.get("wire_api")
                    .or_else(|| kv.get("protocol"))
                    .map(String::as_str),
                &base_url,
            );
            let (api_key, api_key_env) = resolve_import_secret(
                kv.get("api_key").map(String::as_str),
                kv.get("env_key").map(String::as_str),
                cred_map,
                prov_id,
                include_credentials,
                allow_environment,
            );
            let mut models = Vec::new();
            if root_provider.as_deref() == Some(prov_id) {
                if let Some(ref mid) = root_model {
                    models.push(ParsedImportModel {
                        model_id: mid.clone(),
                        display_name: mid.clone(),
                        protocol: wire_proto.clone(),
                        context_window: None,
                    });
                }
            }
            if let Some(mid) = kv.get("model").filter(|s| !s.is_empty()) {
                if !models.iter().any(|m| m.model_id == *mid) {
                    models.push(ParsedImportModel {
                        model_id: mid.clone(),
                        display_name: mid.clone(),
                        protocol: wire_proto.clone(),
                        context_window: None,
                    });
                }
            }
            candidates.push(ParsedImportCandidate {
                id: prov_id.to_string(),
                display_name: kv
                    .get("name")
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| prov_id.to_string()),
                base_url,
                protocol: wire_proto,
                source: source.to_string(),
                models,
                api_key,
                api_key_env,
            });
        }
    }

    // Kimi Code CLI: [providers.<id>] + [models.<alias>]
    let mut kimi_models_by_prov: BTreeMap<String, Vec<ParsedImportModel>> = BTreeMap::new();
    for (section, kv) in tables {
        if let Some(alias) = section.strip_prefix("models.") {
            if let (Some(prov), Some(mid)) = (kv.get("provider"), kv.get("model")) {
                let ctx = kv
                    .get("max_context_size")
                    .or_else(|| kv.get("context_window"))
                    .and_then(|s| s.parse::<u64>().ok());
                kimi_models_by_prov
                    .entry(prov.clone())
                    .or_default()
                    .push(ParsedImportModel {
                        model_id: mid.clone(),
                        display_name: alias.to_string(),
                        protocol: "chat_completions".to_string(),
                        context_window: ctx,
                    });
            }
        }
    }
    for (section, kv) in tables {
        if let Some(prov_id) = section.strip_prefix("providers.") {
            let base_url = kv
                .get("base_url")
                .or_else(|| kv.get("baseURL"))
                .cloned()
                .unwrap_or_default();
            if base_url.is_empty() {
                continue;
            }
            let wire_proto = infer_import_wire_protocol(
                kv.get("type")
                    .or_else(|| kv.get("protocol"))
                    .map(String::as_str),
                &base_url,
            );
            let (api_key, api_key_env) = resolve_import_secret(
                kv.get("api_key").map(String::as_str),
                kv.get("env_key").map(String::as_str),
                cred_map,
                prov_id,
                include_credentials,
                allow_environment,
            );
            let mut models = kimi_models_by_prov.remove(prov_id).unwrap_or_default();
            for m in &mut models {
                m.protocol = wire_proto.clone();
            }
            candidates.push(ParsedImportCandidate {
                id: prov_id.to_string(),
                display_name: kv
                    .get("name")
                    .filter(|s| !s.is_empty())
                    .cloned()
                    .unwrap_or_else(|| prov_id.to_string()),
                base_url,
                protocol: wire_proto,
                source: source.to_string(),
                models,
                api_key,
                api_key_env,
            });
        }
    }

    candidates
}

