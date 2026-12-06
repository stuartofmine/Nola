// SPDX-License-Identifier: Apache-2.0
//! External model configuration import (TOML/JSONC parsing, credential lookup, bridge).

use super::*;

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

pub(super) fn parse_simple_toml(raw: &str) -> BTreeMap<String, BTreeMap<String, Value>> {
    let mut sections: BTreeMap<String, BTreeMap<String, Value>> = BTreeMap::new();
    let mut current_section = String::new();
    for raw_line in raw.lines() {
        let mut in_double = false;
        let mut in_single = false;
        let mut escaped = false;
        let mut cut = raw_line.len();
        for (idx, ch) in raw_line.char_indices() {
            if escaped {
                escaped = false;
                continue;
            }
            match ch {
                '\\' if in_double => escaped = true,
                '"' if !in_single => in_double = !in_double,
                '\'' if !in_double => in_single = !in_single,
                '#' if !in_double && !in_single => {
                    cut = idx;
                    break;
                }
                _ => {}
            }
        }
        let line = raw_line[..cut].trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let inner = line.trim_start_matches('[').trim_end_matches(']').trim();
            let normalized = inner
                .split('.')
                .map(|seg| seg.trim().trim_matches('"').trim_matches('\''))
                .collect::<Vec<_>>()
                .join(".");
            current_section = normalized;
            sections.entry(current_section.clone()).or_default();
            continue;
        }
        if let Some((k_raw, v_raw)) = line.split_once('=') {
            let key = k_raw
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string();
            let v_str = v_raw.trim();
            let val = if (v_str.starts_with('"') && v_str.ends_with('"') && v_str.len() >= 2)
                || (v_str.starts_with('\'') && v_str.ends_with('\'') && v_str.len() >= 2)
            {
                if v_str.starts_with('"') {
                    serde_json::from_str::<String>(v_str)
                        .map(Value::String)
                        .unwrap_or_else(|_| Value::String(v_str[1..v_str.len() - 1].to_string()))
                } else {
                    Value::String(v_str[1..v_str.len() - 1].to_string())
                }
            } else if v_str == "true" {
                Value::Bool(true)
            } else if v_str == "false" {
                Value::Bool(false)
            } else if v_str.starts_with('[') && v_str.ends_with(']') {
                serde_json::from_str::<Value>(v_str).unwrap_or_else(|_| {
                    let inner = &v_str[1..v_str.len() - 1];
                    let items: Vec<Value> = inner
                        .split(',')
                        .map(|s| s.trim().trim_matches('"').trim_matches('\''))
                        .filter(|s| !s.is_empty())
                        .map(|s| Value::String(s.to_string()))
                        .collect();
                    Value::Array(items)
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
        }
    }
    sections
}

pub(super) fn resolve_inline_or_env_secret(raw: Option<&str>, allow_environment: bool) -> Option<String> {
    let val = raw?.trim();
    if val.is_empty() {
        return None;
    }
    if let Some(rest) = val.strip_prefix("{env:").and_then(|s| s.strip_suffix('}')) {
        if allow_environment {
            return std::env::var(rest.trim())
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty());
        }
        return None;
    }
    if let Some(var_name) = val.strip_prefix('$') {
        let name = var_name.trim_matches(|c| c == '{' || c == '}');
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            if allow_environment {
                return std::env::var(name)
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty());
            }
            return None;
        }
    }
    Some(val.to_string())
}

pub(super) fn lookup_credential_in_file(cred_val: &Value, keys: &[&str]) -> Option<String> {
    let obj = cred_val.as_object()?;
    for key in keys {
        if let Some(v) = obj.get(*key) {
            if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                return Some(s.to_string());
            }
            if let Some(sub) = v.as_object() {
                for field in ["key", "api_key", "apiKey", "token", "access_token"] {
                    if let Some(s) = sub
                        .get(field)
                        .and_then(|x| x.as_str())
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

pub(super) fn finalize_credential_state(
    secret: Option<String>,
    include_credentials: bool,
) -> (Option<String>, String) {
    if !include_credentials {
        return (None, "not_requested".to_string());
    }
    if secret.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        (secret, "available".to_string())
    } else {
        (None, "missing".to_string())
    }
}

pub(super) fn extract_import_candidates_from_path(
    path_str: &str,
    src: &str,
) -> Result<Vec<ExtractedImportCandidate>, String> {
    extract_import_candidates_with_options(path_str, src, None, true, true)
}

pub(crate) fn extract_import_candidates_with_options(
    path_str: &str,
    src: &str,
    credential_path: Option<&str>,
    include_credentials: bool,
    allow_environment: bool,
) -> Result<Vec<ExtractedImportCandidate>, String> {
    let p = Path::new(path_str);
    reject_if_symlink(p)?;
    let raw = read_config_file_safe(p)?;
    let cred_doc: Option<Value> = if include_credentials {
        if let Some(cp) = credential_path.filter(|s| !s.trim().is_empty()) {
            let cp_path = Path::new(cp);
            reject_if_symlink(cp_path)?;
            let cred_raw = read_config_file_safe(cp_path)?;
            if let Ok(v) = serde_json::from_str::<Value>(&strip_jsonc(&cred_raw)) {
                Some(v)
            } else {
                let toml_map = parse_simple_toml(&cred_raw);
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
        } else {
            None
        }
    } else {
        None
    };

    let src_lower = src.trim().to_ascii_lowercase();
    let mut out = Vec::new();
    let parsed_json = serde_json::from_str::<Value>(&strip_jsonc(&raw)).ok();

    if let Some(ref parsed) = parsed_json {
        if let Some(providers) = parsed.get("provider").and_then(|v| v.as_object()) {
            for (prov_id, prov_val) in providers {
                let endpoint = prov_val
                    .pointer("/options/baseURL")
                    .or_else(|| prov_val.pointer("/options/base_url"))
                    .or_else(|| prov_val.get("baseURL"))
                    .or_else(|| prov_val.get("base_url"))
                    .or_else(|| prov_val.get("endpoint"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let models: Vec<String> = prov_val
                    .get("models")
                    .map(|mv| {
                        if let Some(obj) = mv.as_object() {
                            obj.keys().cloned().collect()
                        } else if let Some(arr) = mv.as_array() {
                            arr.iter()
                                .filter_map(|m| {
                                    m.as_str()
                                        .or_else(|| m.get("id").and_then(|v| v.as_str()))
                                        .map(ToString::to_string)
                                })
                                .collect()
                        } else {
                            Vec::new()
                        }
                    })
                    .unwrap_or_default();
                let raw_secret = prov_val
                    .pointer("/options/apiKey")
                    .or_else(|| prov_val.pointer("/options/api_key"))
                    .or_else(|| prov_val.get("apiKey"))
                    .or_else(|| prov_val.get("api_key"))
                    .and_then(|v| v.as_str());
                let resolved_secret = resolve_inline_or_env_secret(raw_secret, allow_environment)
                    .or_else(|| {
                        cred_doc
                            .as_ref()
                            .and_then(|cd| lookup_credential_in_file(cd, &[prov_id.as_str()]))
                    });
                let (secret, cred_status) =
                    finalize_credential_state(resolved_secret, include_credentials);
                let display_name = prov_val
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(prov_id)
                    .to_string();
                let inferred_proto = prov_val
                    .get("protocol")
                    .and_then(|v| v.as_str())
                    .or_else(|| {
                        let npm = prov_val.get("npm").and_then(|v| v.as_str()).unwrap_or("");
                        if npm.contains("anthropic") {
                            Some("anthropic")
                        } else if npm.contains("openai") && !npm.contains("compatible") {
                            Some("responses")
                        } else {
                            None
                        }
                    })
                    .unwrap_or("chat_completions");
                let proto = crate::daemon::normalize_wire_protocol(inferred_proto);
                let issue = if endpoint.is_empty() {
                    Some("Missing base URL".to_string())
                } else {
                    None
                };
                out.push(ExtractedImportCandidate {
                    candidate_id: new_id(),
                    connection_id: prov_id.clone(),
                    display_name,
                    source: src.to_string(),
                    endpoint,
                    protocol: proto,
                    models,
                    secret,
                    credential_status: cred_status,
                    issue,
                });
            }
        }
        if let Some(conns) = parsed
            .pointer("/llm/connections")
            .and_then(|v| v.as_array())
        {
            for c in conns {
                let cid = c
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("imported")
                    .to_string();
                let display_name = c
                    .get("name")
                    .or_else(|| c.get("display_name"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&cid)
                    .to_string();
                let endpoint = c
                    .get("endpoint")
                    .or_else(|| c.get("base_url"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let proto = crate::daemon::normalize_wire_protocol(
                    c.get("protocol")
                        .and_then(|v| v.as_str())
                        .or_else(|| {
                            c.get("protocols")
                                .and_then(|v| v.as_array())
                                .and_then(|a| a.first())
                                .and_then(|v| v.as_str())
                        })
                        .unwrap_or("chat_completions"),
                );
                let models: Vec<String> = c
                    .get("models")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|m| {
                                m.get("id")
                                    .or_else(|| m.get("model_id"))
                                    .and_then(|v| v.as_str())
                                    .or_else(|| m.as_str())
                                    .map(ToString::to_string)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let env_secret = if allow_environment {
                    c.get("api_key_env")
                        .and_then(|v| v.as_str())
                        .and_then(|e| std::env::var(e).ok())
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                } else {
                    None
                };
                let resolved_secret = resolve_inline_or_env_secret(
                    c.get("api_key").and_then(|v| v.as_str()),
                    allow_environment,
                )
                .or(env_secret)
                .or_else(|| {
                    cred_doc
                        .as_ref()
                        .and_then(|cd| lookup_credential_in_file(cd, &[cid.as_str()]))
                });
                let (secret, cred_status) =
                    finalize_credential_state(resolved_secret, include_credentials);
                let issue = if endpoint.is_empty() {
                    Some("Missing base URL".to_string())
                } else {
                    None
                };
                out.push(ExtractedImportCandidate {
                    candidate_id: new_id(),
                    connection_id: cid,
                    display_name,
                    source: src.to_string(),
                    endpoint,
                    protocol: proto,
                    models,
                    secret,
                    credential_status: cred_status,
                    issue,
                });
            }
        }
    }

    if out.is_empty() && parsed_json.is_none() {
        let toml = parse_simple_toml(&raw);
        let top = toml.get("");
        let top_model = top
            .and_then(|t| t.get("model"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let top_provider = top
            .and_then(|t| {
                t.get("model_provider")
                    .or_else(|| t.get("default_provider"))
            })
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        let mut models_by_provider: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (sec, kvs) in &toml {
            if let Some(mkey) = sec.strip_prefix("models.") {
                let prov = kvs
                    .get("provider")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let mid = kvs
                    .get("model")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or(mkey)
                    .to_string();
                if !prov.is_empty() && !mid.is_empty() {
                    let entry = models_by_provider.entry(prov).or_default();
                    if !entry.contains(&mid) {
                        entry.push(mid);
                    }
                }
            }
        }

        let has_codex_subscription_only = cred_doc.as_ref().is_some_and(|cd| {
            let has_api_key = cd
                .get("OPENAI_API_KEY")
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty());
            let has_sub = cd.get("tokens").is_some_and(|v| v.is_object())
                || cd.get("auth_mode").and_then(|v| v.as_str()) == Some("chatgpt");
            !has_api_key && has_sub
        });

        for (sec, kvs) in &toml {
            let prov_id = if let Some(id) = sec.strip_prefix("model_providers.") {
                id
            } else if let Some(id) = sec.strip_prefix("providers.") {
                id
            } else {
                continue;
            };
            if prov_id.contains('.') || prov_id.is_empty() {
                continue;
            }
            let display_name = kvs
                .get("name")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(prov_id)
                .to_string();
            let endpoint = kvs
                .get("base_url")
                .or_else(|| kvs.get("baseURL"))
                .or_else(|| kvs.get("endpoint"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let wire_raw = kvs
                .get("wire_api")
                .or_else(|| kvs.get("protocol"))
                .or_else(|| kvs.get("type"))
                .and_then(|v| v.as_str())
                .unwrap_or(if src_lower == "codex" {
                    "responses"
                } else {
                    "chat_completions"
                });
            let proto = if wire_raw.to_ascii_lowercase().contains("anthropic") {
                "anthropic".to_string()
            } else if wire_raw.to_ascii_lowercase().contains("responses") {
                "responses".to_string()
            } else {
                "chat_completions".to_string()
            };
            let env_key = kvs
                .get("env_key")
                .or_else(|| kvs.get("api_key_env"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let env_secret = if allow_environment {
                env_key
                    .and_then(|ek| std::env::var(ek).ok())
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            } else {
                None
            };
            let cred_keys: Vec<&str> = match env_key {
                Some(ek) => vec![ek, prov_id, "OPENAI_API_KEY"],
                None => vec![prov_id, "OPENAI_API_KEY"],
            };
            let resolved_secret = resolve_inline_or_env_secret(
                kvs.get("api_key")
                    .or_else(|| kvs.get("apiKey"))
                    .and_then(|v| v.as_str()),
                allow_environment,
            )
            .or(env_secret)
            .or_else(|| {
                cred_doc
                    .as_ref()
                    .and_then(|cd| lookup_credential_in_file(cd, &cred_keys))
            });
            let (secret, cred_status) =
                finalize_credential_state(resolved_secret, include_credentials);
            let mut models = models_by_provider.remove(prov_id).unwrap_or_default();
            if let Some(m) = kvs
                .get("model")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if !models.iter().any(|x| x == m) {
                    models.push(m.to_string());
                }
            }
            if top_provider.as_deref() == Some(prov_id) {
                if let Some(ref tm) = top_model {
                    if !models.iter().any(|x| x == tm) {
                        models.push(tm.clone());
                    }
                }
            }
            let issue = if endpoint.is_empty() {
                Some("Missing base URL".to_string())
            } else if include_credentials && secret.is_none() && has_codex_subscription_only {
                Some("subscription_credential_reuse_not_supported".to_string())
            } else {
                None
            };
            out.push(ExtractedImportCandidate {
                candidate_id: new_id(),
                connection_id: format!("{src_lower}-{prov_id}"),
                display_name,
                source: src.to_string(),
                endpoint,
                protocol: proto,
                models,
                secret,
                credential_status: cred_status,
                issue,
            });
        }

        if out.is_empty() && src_lower == "codex" && (top_model.is_some() || top_provider.is_some())
        {
            let prov_name = top_provider.unwrap_or_else(|| "openai".to_string());
            let env_secret = if allow_environment {
                std::env::var("OPENAI_API_KEY")
                    .ok()
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
            } else {
                None
            };
            let resolved_secret = env_secret.or_else(|| {
                cred_doc
                    .as_ref()
                    .and_then(|cd| lookup_credential_in_file(cd, &["OPENAI_API_KEY", &prov_name]))
            });
            let (secret, cred_status) =
                finalize_credential_state(resolved_secret, include_credentials);
            let issue = if include_credentials && secret.is_none() && has_codex_subscription_only {
                Some("subscription_credential_reuse_not_supported".to_string())
            } else {
                None
            };
            let models = top_model.into_iter().collect();
            out.push(ExtractedImportCandidate {
                candidate_id: new_id(),
                connection_id: format!("codex-{prov_name}"),
                display_name: if prov_name == "openai" {
                    "OpenAI (Codex)".to_string()
                } else {
                    prov_name
                },
                source: src.to_string(),
                endpoint: "https://api.openai.com/v1".to_string(),
                protocol: "responses".to_string(),
                models,
                secret,
                credential_status: cred_status,
                issue,
            });
        }
    }

    Ok(out)
}

pub(super) fn commit_import_candidates(
    store: &Store,
    candidates: &[ExtractedImportCandidate],
    store_secrets: bool,
) -> Result<Vec<String>, String> {
    let mut cfg = load_active_config(store);
    let mut imported_ids = Vec::new();
    let mut imported_sources: BTreeMap<String, String> = BTreeMap::new();
    for cand in candidates {
        let cid = if cand.connection_id.trim().is_empty() {
            new_id()
        } else {
            cand.connection_id.clone()
        };
        let models: Vec<ModelEntry> = cand
            .models
            .iter()
            .map(|s| ModelEntry {
                id: s.clone(),
                context_window: None,
                compact_threshold_tokens: None,
                max_output_tokens: None,
                temperature: None,
                top_p: None,
                top_k: None,
                reasoning_effort: None,
                capabilities: None,
            })
            .collect();
        let api_key = if store_secrets {
            cand.secret.clone()
        } else {
            None
        };
        if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == cid) {
            if !cand.endpoint.trim().is_empty() {
                existing.endpoint = cand.endpoint.clone();
            }
            if !cand.protocol.is_empty() {
                existing.protocol = Some(cand.protocol.clone());
            }
            if api_key.is_some() {
                existing.api_key = api_key;
            }
            for m in models {
                if !existing.models.iter().any(|e| e.id == m.id) {
                    existing.models.push(m);
                }
            }
        } else if !cand.endpoint.trim().is_empty() {
            cfg.llm.connections.push(ConnectionConfig {
                id: cid.clone(),
                endpoint: cand.endpoint.clone(),
                protocol: Some(cand.protocol.clone()),
                provider: None,
                api_key,
                api_key_env: None,
                models,
            });
        } else {
            // Skip candidates with empty endpoint when no existing connection matches.
            continue;
        }
        if !cand.display_name.is_empty() && cand.display_name != cid {
            cfg.connection_extras.entry(cid.clone()).or_default().name =
                Some(cand.display_name.clone());
        }
        imported_sources.insert(cid.clone(), cand.source.clone());
        imported_ids.push(cid);
    }
    if !imported_ids.is_empty() {
        save_applied_config(store, &cfg)?;
        for cid in &imported_ids {
            let src = imported_sources
                .get(cid)
                .map(String::as_str)
                .unwrap_or("import");
            let _ = upsert_model_connection_module_record(store, &cfg, cid, src);
        }
    }
    Ok(imported_ids)
}

pub(super) fn candidate_to_mac_import_json(
    cand: &ExtractedImportCandidate,
    existing_rev: Option<i64>,
    existing_account_id: Option<&str>,
) -> Value {
    let models: Vec<Value> = cand
        .models
        .iter()
        .map(|mid| {
            json!({
                "model_id": mid,
                "display_name": mid,
                "protocol": cand.protocol,
                "context_window": Value::Null,
                "output_limit": Value::Null,
                "modalities": ["text"],
                "reasoning_levels": [],
                "summary_supported": Value::Null,
                "execution_capabilities": Value::Null
            })
        })
        .collect();
    let issue = cand.issue.clone().or_else(|| {
        if cand.endpoint.trim().is_empty() {
            Some("Missing base URL".to_string())
        } else {
            None
        }
    });
    json!({
        "candidate_id": cand.candidate_id,
        "connection": {
            "id": cand.connection_id,
            "display_name": cand.display_name,
            "base_url": cand.endpoint,
            "protocols": [cand.protocol],
            "account_id": existing_account_id.map(|s| json!(s)).unwrap_or(Value::Null),
            "source": cand.source,
            "source_id": cand.connection_id,
            "enabled": true
        },
        "models": models,
        "credential_status": cand.credential_status,
        "issue": issue,
        "existing_revision": existing_rev
    })
}

pub(super) fn handle_model_import_bridge_cmd(
    store: &Store,
    suite: &ModulesSuite,
    args: &[String],
) -> Result<u8, String> {
    let mut cli_op: Option<String> = None;
    let mut cli_source: Option<String> = None;
    let mut cli_path: Option<String> = None;
    let mut cli_plan_id: Option<String> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--operation" | "--op" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    cli_op = Some(v.clone());
                }
            }
            "--source" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    cli_source = Some(v.clone());
                }
            }
            "--path" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    cli_path = Some(v.clone());
                }
            }
            "--plan-id" => {
                i += 1;
                if let Some(v) = args.get(i) {
                    cli_plan_id = Some(v.clone());
                }
            }
            other if !other.starts_with('-') && cli_op.is_none() => {
                cli_op = Some(other.to_string());
            }
            _ => {}
        }
        i += 1;
    }

    // One-shot CLI mode when explicit CLI operation or terminal stdin
    if cli_op.is_some() || io::stdin().is_terminal() {
        let operation = cli_op.as_deref().unwrap_or("discover").to_ascii_lowercase();
        let src_name = cli_source.unwrap_or_else(|| "open_code".to_string());
        let response = match operation.as_str() {
            "plan" => {
                let candidates = if let Some(ref p) = cli_path {
                    extract_import_candidates_from_path(p, &src_name)?
                } else {
                    Vec::new()
                };
                let plan_id = new_id();
                let cand_json: Vec<Value> = candidates
                    .iter()
                    .map(|c| {
                        json!({
                            "id": c.connection_id,
                            "source": c.source,
                            "endpoint": c.endpoint,
                            "protocol": c.protocol,
                            "models": c.models,
                            "has_api_key": c.secret.is_some()
                        })
                    })
                    .collect();
                let plan = json!({
                    "ok": true,
                    "operation": "plan",
                    "plan_id": plan_id,
                    "source": src_name,
                    "path": cli_path,
                    "candidates": cand_json,
                    "expires_at_ms": now_ms().saturating_add(300_000)
                });
                let _ = store.set_kv(&format!("model_import_plan:{plan_id}"), &plan);
                plan
            }
            "commit" => {
                let raw_cands: Vec<Value> = if let Some(ref pid) = cli_plan_id {
                    store
                        .get_kv(&format!("model_import_plan:{pid}"))
                        .ok()
                        .flatten()
                        .and_then(|v| v.get("candidates").and_then(|c| c.as_array()).cloned())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                let extracted: Vec<ExtractedImportCandidate> = raw_cands
                    .iter()
                    .map(|c| ExtractedImportCandidate {
                        candidate_id: new_id(),
                        connection_id: c
                            .get("id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        display_name: c
                            .get("name")
                            .or_else(|| c.get("id"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("imported")
                            .to_string(),
                        source: src_name.clone(),
                        endpoint: c
                            .get("endpoint")
                            .or_else(|| c.get("base_url"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        protocol: c
                            .get("protocol")
                            .and_then(|v| v.as_str())
                            .unwrap_or("chat_completions")
                            .to_string(),
                        models: c
                            .get("models")
                            .and_then(|v| v.as_array())
                            .map(|a| {
                                a.iter()
                                    .filter_map(|m| m.as_str().map(ToString::to_string))
                                    .collect()
                            })
                            .unwrap_or_default(),
                        secret: None,
                        credential_status: "missing".into(),
                        issue: None,
                    })
                    .collect();
                let imported_ids = commit_import_candidates(store, &extracted, false)?;
                json!({
                    "ok": true,
                    "operation": "commit",
                    "plan_id": cli_plan_id,
                    "imported": imported_ids.len(),
                    "connection_ids": imported_ids
                })
            }
            _ => {
                let mut candidates = Vec::new();
                let mut checked_paths = Vec::new();
                if let Some(ref p) = cli_path {
                    checked_paths.push(p.clone());
                    if let Ok(found) = extract_import_candidates_from_path(p, &src_name) {
                        for c in found {
                            candidates.push(json!({
                                "id": c.connection_id,
                                "source": c.source,
                                "endpoint": c.endpoint,
                                "protocol": c.protocol,
                                "models": c.models,
                                "has_api_key": c.secret.is_some()
                            }));
                        }
                    }
                } else {
                    let home = default_home_dir();
                    for (sname, p) in [
                        ("open_code", home.join(".config/opencode/opencode.json")),
                        ("nola", home.join(".nola/config.jsonc")),
                    ] {
                        if p.is_file() {
                            let ps = p.display().to_string();
                            checked_paths.push(ps.clone());
                            if let Ok(found) = extract_import_candidates_from_path(&ps, sname) {
                                for c in found {
                                    candidates.push(json!({
                                        "id": c.connection_id,
                                        "source": c.source,
                                        "endpoint": c.endpoint,
                                        "protocol": c.protocol,
                                        "models": c.models,
                                        "has_api_key": c.secret.is_some()
                                    }));
                                }
                            }
                        }
                    }
                }
                json!({
                    "ok": true,
                    "operation": "discover",
                    "source": src_name,
                    "checked_paths": checked_paths,
                    "candidates": candidates
                })
            }
        };
        emit_compact_json_line(&response);
        return Ok(0);
    }

    // Long-lived NDJSON line-by-line bridge loop (zero EOF deadlock for macOS `MacModelImportBridge`)
    let mut reader = BufReader::new(io::stdin());
    let mut plans: BTreeMap<String, (bool, Vec<ExtractedImportCandidate>)> = BTreeMap::new();
    let mut line = String::new();
    loop {
        line.clear();
        let n = reader
            .read_line(&mut line)
            .map_err(|e| format!("model-import-bridge stdin read error: {e}"))?;
        if n == 0 {
            break;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let frame: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                emit_compact_json_line(&json!({
                    "type": "error",
                    "error": format!("invalid JSON frame: {e}")
                }));
                continue;
            }
        };

        let request_id = frame
            .get("request_id")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let msg_type = frame
            .get("type")
            .or_else(|| frame.get("operation"))
            .or_else(|| frame.get("action"))
            .and_then(|v| v.as_str())
            .unwrap_or("discover")
            .trim()
            .to_ascii_lowercase();
        let req = frame.get("request").unwrap_or(&frame);

        let reply: Value = match msg_type.as_str() {
            "plan" => {
                let src_name = req
                    .get("source")
                    .and_then(|v| v.as_str())
                    .unwrap_or("open_code")
                    .to_string();
                let include_credentials = req
                    .get("include_credentials")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let allow_environment = req
                    .get("allow_environment")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let credential_path = req
                    .get("credential_path")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let path_str = req.get("path").and_then(|v| v.as_str());
                match path_str {
                    Some(p) => match extract_import_candidates_with_options(
                        p,
                        &src_name,
                        credential_path,
                        include_credentials,
                        allow_environment,
                    ) {
                        Ok(candidates) => {
                            let plan_id = new_id();
                            let active_cfg = load_active_config(store);
                            let mac_cands: Vec<Value> = candidates
                                .iter()
                                .map(|c| {
                                    let existing_rec = suite
                                        .get_record::<Value>("model_connection", &c.connection_id)
                                        .ok()
                                        .flatten();
                                    let existing_rev = existing_rec
                                        .as_ref()
                                        .and_then(|r| r.get("revision").and_then(|v| v.as_i64()))
                                        .or_else(|| {
                                            active_cfg
                                                .llm
                                                .connections
                                                .iter()
                                                .any(|ex| ex.id == c.connection_id)
                                                .then_some(1i64)
                                        });
                                    let existing_acct_id = existing_rec
                                        .as_ref()
                                        .and_then(|r| r.get("account_id").and_then(|v| v.as_str()))
                                        .filter(|s| !s.trim().is_empty());
                                    candidate_to_mac_import_json(c, existing_rev, existing_acct_id)
                                })
                                .collect();
                            let plan_obj = json!({
                                "plan_id": plan_id,
                                "candidates": mac_cands,
                                "expires_at_ms": now_ms().saturating_add(300_000)
                            });
                            plans.insert(plan_id.clone(), (include_credentials, candidates));
                            let _ =
                                store.set_kv(&format!("model_import_plan:{plan_id}"), &plan_obj);
                            if let Some(ref rid) = request_id {
                                json!({
                                    "type": "plan",
                                    "request_id": rid,
                                    "plan": plan_obj
                                })
                            } else {
                                json!({
                                    "ok": true,
                                    "operation": "plan",
                                    "plan_id": plan_id,
                                    "plan": plan_obj,
                                    "candidates": plan_obj["candidates"]
                                })
                            }
                        }
                        Err(err) => json!({
                            "type": "error",
                            "request_id": request_id,
                            "error": err
                        }),
                    },
                    None => json!({
                        "type": "error",
                        "request_id": request_id,
                        "error": "missing 'path' in plan request"
                    }),
                }
            }
            "commit" => {
                let plan_id = req
                    .get("plan_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let selections = req
                    .get("selections")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                if let Some((may_store_creds, plan_cands)) = plans.remove(&plan_id) {
                    let mut selection_opts: BTreeMap<String, (Option<String>, bool, bool)> =
                        BTreeMap::new();
                    for s in &selections {
                        if let Some(cid) = s.get("candidate_id").and_then(|v| v.as_str()) {
                            let disp = s
                                .get("display_name")
                                .and_then(|v| v.as_str())
                                .map(str::trim)
                                .filter(|x| !x.is_empty())
                                .map(ToString::to_string);
                            let upd = s
                                .get("update_existing")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(false);
                            let enable = s
                                .get("enable_models")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(true);
                            selection_opts.insert(cid.to_string(), (disp, upd, enable));
                        }
                    }
                    let chosen: Vec<ExtractedImportCandidate> = if selection_opts.is_empty() {
                        plan_cands
                    } else {
                        plan_cands
                            .into_iter()
                            .filter(|c| selection_opts.contains_key(&c.candidate_id))
                            .map(|mut c| {
                                if let Some((Some(disp), _, _)) =
                                    selection_opts.get(&c.candidate_id)
                                {
                                    c.display_name = disp.clone();
                                }
                                c
                            })
                            .collect()
                    };

                    // Filter out existing connections where update_existing was not approved
                    let mut approved_to_commit: Vec<ExtractedImportCandidate> = Vec::new();
                    let mut skipped_results: Vec<Value> = Vec::new();
                    for cand in chosen {
                        let existing_rec = suite
                            .get_record::<Value>("model_connection", &cand.connection_id)
                            .ok()
                            .flatten();
                        let update_ok = selection_opts
                            .get(&cand.candidate_id)
                            .map(|(_, upd, _)| *upd)
                            .unwrap_or(true);
                        if existing_rec.is_some() && !update_ok {
                            skipped_results.push(json!({
                                "candidate_id": cand.candidate_id,
                                "connection_id": cand.connection_id,
                                "status": "skipped",
                                "error": "Existing connection requires update confirmation"
                            }));
                        } else {
                            approved_to_commit.push(cand);
                        }
                    }

                    // Perform interactive `credential_request` -> `credential_saved` handshake with macOS when framed & secrets included
                    let mut saved_accounts: BTreeMap<String, (String, String)> = BTreeMap::new();
                    let mut handshake_failed: Option<String> = None;
                    if may_store_creds {
                        if let Some(ref rid) = request_id {
                            for cand in &approved_to_commit {
                                if let Some(ref secret) = cand.secret {
                                    let nonce = new_id();
                                    let existing_acct = suite
                                        .get_record::<Value>(
                                            "model_connection",
                                            &cand.connection_id,
                                        )
                                        .ok()
                                        .flatten()
                                        .and_then(|r| {
                                            r.get("account_id")
                                                .and_then(|v| v.as_str())
                                                .filter(|s| !s.trim().is_empty())
                                                .map(ToString::to_string)
                                        });
                                    let account_id = existing_acct
                                        .unwrap_or_else(|| format!("import-account-{}", new_id()));
                                    emit_compact_json_line(&json!({
                                        "type": "credential_request",
                                        "request_id": rid,
                                        "nonce": nonce,
                                        "connection_id": cand.connection_id,
                                        "endpoint": cand.endpoint,
                                        "protocols": [cand.protocol],
                                        "account_id": account_id,
                                        "secret": secret
                                    }));
                                    let mut ack_line = String::new();
                                    match reader.read_line(&mut ack_line) {
                                        Ok(0) => {
                                            handshake_failed = Some(
                                                "host closed pipe during credential_request".into(),
                                            );
                                            break;
                                        }
                                        Ok(_) => {
                                            if let Ok(ack) =
                                                serde_json::from_str::<Value>(ack_line.trim())
                                            {
                                                if ack.get("type").and_then(|v| v.as_str())
                                                    == Some("credential_saved")
                                                    && ack.get("nonce").and_then(|v| v.as_str())
                                                        == Some(nonce.as_str())
                                                {
                                                    if let Some(r) = ack
                                                        .get("reference")
                                                        .and_then(|v| v.as_str())
                                                    {
                                                        saved_accounts.insert(
                                                            cand.connection_id.clone(),
                                                            (account_id, r.to_string()),
                                                        );
                                                    }
                                                } else {
                                                    handshake_failed = Some(
                                                        "unexpected credential_saved reply".into(),
                                                    );
                                                    break;
                                                }
                                            }
                                        }
                                        Err(e) => {
                                            handshake_failed = Some(e.to_string());
                                            break;
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if let Some(err) = handshake_failed {
                        json!({
                            "type": "error",
                            "request_id": request_id,
                            "error": err
                        })
                    } else {
                        // When framed (macOS Keychain holds secrets), never write raw secrets into SQLite KV config.
                        let write_plaintext_secret = request_id.is_none() && may_store_creds;
                        match commit_import_candidates(
                            store,
                            &approved_to_commit,
                            write_plaintext_secret,
                        ) {
                            Ok(_) => {
                                let ts = now_ms();
                                if !saved_accounts.is_empty() {
                                    let mut cfg = load_active_config(store);
                                    for (cid, (_, cref)) in &saved_accounts {
                                        cfg.connection_extras
                                            .entry(cid.clone())
                                            .or_default()
                                            .credential_ref = Some(cref.clone());
                                    }
                                    let _ = save_applied_config(store, &cfg);
                                }
                                let mut results = skipped_results;
                                for cand in &approved_to_commit {
                                    let existing_conn = suite
                                        .get_record::<Value>(
                                            "model_connection",
                                            &cand.connection_id,
                                        )
                                        .ok()
                                        .flatten();
                                    let mut account_id_for_conn = existing_conn
                                        .as_ref()
                                        .and_then(|r| r.get("account_id").and_then(|v| v.as_str()))
                                        .filter(|s| !s.trim().is_empty())
                                        .map(ToString::to_string);
                                    if let Some((acct_id, cref)) =
                                        saved_accounts.get(&cand.connection_id)
                                    {
                                        let prev_acct_rev = suite
                                            .get_record::<Value>("model_account", acct_id)
                                            .ok()
                                            .flatten()
                                            .and_then(|v| {
                                                v.get("revision").and_then(|r| r.as_i64())
                                            })
                                            .unwrap_or(0);
                                        let acct_rec = json!({
                                            "id": acct_id,
                                            "account_id": acct_id,
                                            "display_name": cand.display_name,
                                            "source": cand.source,
                                            "credential_ref": cref,
                                            "state": "ready",
                                            "revision": prev_acct_rev + 1,
                                            "updated_at_ms": ts
                                        });
                                        if let Err(e) =
                                            suite.upsert_record("model_account", acct_id, &acct_rec)
                                        {
                                            results.push(json!({
                                                "candidate_id": cand.candidate_id,
                                                "connection_id": cand.connection_id,
                                                "status": "failed",
                                                "error": e.to_string()
                                            }));
                                            continue;
                                        }
                                        account_id_for_conn = Some(acct_id.clone());
                                    }

                                    let prev_rev = existing_conn
                                        .as_ref()
                                        .and_then(|v| v.get("revision").and_then(|r| r.as_i64()))
                                        .unwrap_or(0);
                                    let catalog_models: Vec<Value> = cand
                                        .models
                                        .iter()
                                        .filter_map(|mid| {
                                            crate::daemon::normalize_catalog_model_entry(
                                                &Value::String(mid.clone()),
                                                &cand.protocol,
                                            )
                                        })
                                        .collect();
                                    let catalog_val = if !catalog_models.is_empty() {
                                        json!({
                                            "observed_at_ms": ts,
                                            "source": cand.source,
                                            "models": catalog_models
                                        })
                                    } else {
                                        existing_conn
                                            .as_ref()
                                            .and_then(|r| r.get("catalog").cloned())
                                            .unwrap_or(Value::Null)
                                    };
                                    let conn_rec = json!({
                                        "id": cand.connection_id,
                                        "connection_id": cand.connection_id,
                                        "display_name": cand.display_name,
                                        "base_url": cand.endpoint,
                                        "protocols": [cand.protocol],
                                        "account_id": account_id_for_conn,
                                        "source": cand.source,
                                        "source_id": cand.connection_id,
                                        "enabled": true,
                                        "revision": prev_rev + 1,
                                        "updated_at_ms": ts,
                                        "catalog": catalog_val
                                    });
                                    if let Err(e) = suite.upsert_record(
                                        "model_connection",
                                        &cand.connection_id,
                                        &conn_rec,
                                    ) {
                                        results.push(json!({
                                            "candidate_id": cand.candidate_id,
                                            "connection_id": cand.connection_id,
                                            "status": "failed",
                                            "error": e.to_string()
                                        }));
                                        continue;
                                    }

                                    let enable_models = selection_opts
                                        .get(&cand.candidate_id)
                                        .map(|(_, _, en)| *en)
                                        .unwrap_or(true);
                                    if enable_models && !cand.models.is_empty() {
                                        let enable_keys: Vec<String> = cand
                                            .models
                                            .iter()
                                            .map(|mid| format!("{}:{mid}", cand.protocol))
                                            .collect();
                                        let _ = crate::daemon::sync_connection_model_profiles(
                                            store,
                                            suite,
                                            &conn_rec,
                                            &enable_keys,
                                            None,
                                            ts,
                                        );
                                    }

                                    results.push(json!({
                                        "candidate_id": cand.candidate_id,
                                        "connection_id": cand.connection_id,
                                        "status": "imported",
                                        "error": Value::Null
                                    }));
                                }
                                if let Some(ref rid) = request_id {
                                    json!({
                                        "type": "commit",
                                        "request_id": rid,
                                        "results": results
                                    })
                                } else {
                                    json!({
                                        "ok": true,
                                        "operation": "commit",
                                        "plan_id": plan_id,
                                        "results": results
                                    })
                                }
                            }
                            Err(err) => json!({
                                "type": "error",
                                "request_id": request_id,
                                "error": err
                            }),
                        }
                    }
                } else {
                    json!({
                        "type": "error",
                        "request_id": request_id,
                        "error": format!("unknown or expired import plan '{plan_id}'")
                    })
                }
            }
            "probe_prepare" => {
                let conn_id = req
                    .get("connection_id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let expected_rev = req
                    .get("expected_revision")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(1);
                let model_id = req.get("model_id").and_then(|v| v.as_str()).unwrap_or("");
                let proto = req
                    .get("protocol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("chat_completions");
                let cfg = load_active_config(store);
                let meta = resolve_probe_connection_metadata(store, &cfg, conn_id, req);
                let binding_input = format!(
                    "{conn_id}:{expected_rev}:{model_id}:{proto}:{}:{}",
                    meta.account_id.as_deref().unwrap_or(""),
                    meta.credential_secret
                );
                let confirmation = json!({
                    "request_id": new_id(),
                    "connection_id": conn_id,
                    "expected_revision": expected_rev,
                    "account_id": meta.account_id,
                    "account_revision": meta.account_revision,
                    "credential_binding": sha256_hex(binding_input.as_bytes()),
                    "model_id": model_id,
                    "protocol": proto,
                    "max_requests": 1,
                    "acknowledge_possible_charges": false
                });
                json!({
                    "type": "probe_prepare",
                    "request_id": request_id,
                    "confirmation": confirmation
                })
            }
            "probe" => {
                let ack = req
                    .get("acknowledge_possible_charges")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if !ack {
                    json!({
                        "type": "error",
                        "request_id": request_id,
                        "error": "probe requires acknowledge_possible_charges: true"
                    })
                } else {
                    let conn_id = req
                        .get("connection_id")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let expected_rev = req
                        .get("expected_revision")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(1);
                    let model_id = req.get("model_id").and_then(|v| v.as_str()).unwrap_or("");
                    let proto = req
                        .get("protocol")
                        .and_then(|v| v.as_str())
                        .unwrap_or("chat_completions");
                    let cred_binding = req
                        .get("credential_binding")
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let cfg = load_active_config(store);
                    let existing_rec = suite
                        .get_record::<Value>("model_connection", conn_id)
                        .ok()
                        .flatten();
                    let meta = resolve_probe_connection_metadata(store, &cfg, conn_id, req);

                    // Obtain API key: prefer credential_read_request handshake when account_id is present & framed
                    let mut api_key = cfg
                        .llm
                        .connections
                        .iter()
                        .find(|c| c.id == conn_id)
                        .and_then(|c| c.api_key.as_deref())
                        .filter(|s| !s.trim().is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_default();
                    let mut cred_error: Option<String> = None;
                    if api_key.is_empty() {
                        if let (Some(ref acct_id), Some(ref rid)) = (&meta.account_id, &request_id)
                        {
                            let nonce = new_id();
                            emit_compact_json_line(&json!({
                                "type": "credential_read_request",
                                "request_id": rid,
                                "nonce": nonce,
                                "connection_id": conn_id,
                                "endpoint": meta.base_url,
                                "protocol": proto,
                                "account_id": acct_id
                            }));
                            let mut cred_line = String::new();
                            match reader.read_line(&mut cred_line) {
                                Ok(0) => {
                                    cred_error =
                                        Some("stdin closed awaiting credential_read".into());
                                }
                                Ok(_) => {
                                    if let Ok(cred_frame) =
                                        serde_json::from_str::<Value>(cred_line.trim())
                                    {
                                        if cred_frame.get("type").and_then(|v| v.as_str())
                                            == Some("credential_read")
                                            && cred_frame.get("nonce").and_then(|v| v.as_str())
                                                == Some(nonce.as_str())
                                        {
                                            api_key = cred_frame
                                                .get("secret")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("")
                                                .to_string();
                                        } else {
                                            cred_error = Some(
                                                "invalid credential_read handshake frame".into(),
                                            );
                                        }
                                    } else {
                                        cred_error =
                                            Some("malformed credential_read JSON frame".into());
                                    }
                                }
                                Err(e) => {
                                    cred_error = Some(format!("credential_read IO error: {e}"));
                                }
                            }
                        }
                    }

                    if let Some(err_msg) = cred_error {
                        json!({
                            "type": "error",
                            "request_id": request_id,
                            "error": err_msg
                        })
                    } else if meta.base_url.trim().is_empty() {
                        json!({
                            "type": "error",
                            "request_id": request_id,
                            "error": "missing base_url for connection probe"
                        })
                    } else {
                        match perform_text_generation_probe(
                            conn_id,
                            &meta.base_url,
                            proto,
                            model_id,
                            &api_key,
                        ) {
                            Ok(()) => {
                                let ts = now_ms();
                                let existing_rev = existing_rec
                                    .as_ref()
                                    .and_then(|r| r.get("revision").and_then(|v| v.as_i64()))
                                    .unwrap_or(0);
                                let next_rev = existing_rev.max(expected_rev) + 1;

                                // Preserve ALL existing connection fields & catalog models
                                let mut rec = existing_rec.unwrap_or_else(|| {
                                    json!({
                                        "id": conn_id,
                                        "display_name": meta.display_name,
                                        "base_url": meta.base_url,
                                        "protocols": [proto],
                                        "account_id": meta.account_id,
                                        "source": "nola",
                                        "source_id": conn_id,
                                        "enabled": true
                                    })
                                });
                                let mut models_list: Vec<Value> = rec
                                    .pointer("/catalog/models")
                                    .and_then(|v| v.as_array())
                                    .cloned()
                                    .unwrap_or_default();
                                let has_model = models_list.iter().any(|m| {
                                    m.get("model_id").and_then(|v| v.as_str()) == Some(model_id)
                                        && m.get("protocol")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or(proto)
                                            == proto
                                });
                                if !has_model && !model_id.is_empty() {
                                    models_list.push(json!({
                                        "model_id": model_id,
                                        "display_name": model_id,
                                        "protocol": proto,
                                        "context_window": Value::Null,
                                        "output_limit": 16384,
                                        "modalities": ["text"],
                                        "reasoning_levels": [],
                                        "summary_supported": Value::Null,
                                        "execution_capabilities": Value::Null
                                    }));
                                }
                                let catalog_source = rec
                                    .pointer("/catalog/source")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("probe")
                                    .to_string();
                                let catalog_val = json!({
                                    "observed_at_ms": ts,
                                    "source": catalog_source,
                                    "models": models_list
                                });

                                let mut assessments: Vec<Value> = rec
                                    .get("capability_assessments")
                                    .and_then(|v| v.as_array())
                                    .cloned()
                                    .unwrap_or_default();
                                let mut existing_override = Value::Null;
                                if let Some(pos) = assessments.iter().position(|a| {
                                    a.get("model_id").and_then(|v| v.as_str()) == Some(model_id)
                                        && a.get("protocol").and_then(|v| v.as_str()) == Some(proto)
                                }) {
                                    existing_override = assessments[pos]
                                        .get("user_override")
                                        .cloned()
                                        .unwrap_or(Value::Null);
                                    assessments.remove(pos);
                                }
                                assessments.push(json!({
                                    "model_id": model_id,
                                    "protocol": proto,
                                    "evidence": {
                                        "text_generation": true,
                                        "account_revision": meta.account_revision,
                                        "credential_binding": cred_binding,
                                        "observed_at_ms": ts
                                    },
                                    "user_override": existing_override
                                }));

                                let existing_protocols: Vec<Value> = rec
                                    .get("protocols")
                                    .and_then(|v| v.as_array())
                                    .filter(|a| !a.is_empty())
                                    .cloned()
                                    .unwrap_or_else(|| vec![json!(proto)]);
                                let conn_source = rec
                                    .get("source")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("nola")
                                    .to_string();
                                let conn_source_id = rec
                                    .get("source_id")
                                    .cloned()
                                    .unwrap_or_else(|| json!(conn_id));
                                let conn_enabled =
                                    rec.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
                                if let Some(obj) = rec.as_object_mut() {
                                    obj.insert("id".into(), json!(conn_id));
                                    obj.insert("display_name".into(), json!(meta.display_name));
                                    obj.insert("base_url".into(), json!(meta.base_url));
                                    obj.insert(
                                        "protocols".into(),
                                        Value::Array(existing_protocols.clone()),
                                    );
                                    obj.insert("account_id".into(), json!(meta.account_id));
                                    obj.insert("source".into(), json!(conn_source));
                                    obj.insert("source_id".into(), conn_source_id.clone());
                                    obj.insert("enabled".into(), json!(conn_enabled));
                                    obj.insert("revision".into(), json!(next_rev));
                                    obj.insert("updated_at_ms".into(), json!(ts));
                                    obj.insert("catalog".into(), catalog_val.clone());
                                    obj.insert("capability_assessments".into(), json!(assessments));
                                }
                                let _ = suite.upsert_record("model_connection", conn_id, &rec);

                                let snapshot = json!({
                                    "revision": next_rev,
                                    "document": {
                                        "format_version": 1,
                                        "connection": {
                                            "id": conn_id,
                                            "display_name": meta.display_name,
                                            "base_url": meta.base_url,
                                            "protocols": existing_protocols,
                                            "account_id": meta.account_id,
                                            "source": conn_source,
                                            "source_id": conn_source_id,
                                            "enabled": conn_enabled
                                        },
                                        "catalog": catalog_val,
                                        "capability_assessments": assessments
                                    }
                                });
                                json!({
                                    "type": "probe",
                                    "request_id": request_id,
                                    "snapshot": snapshot
                                })
                            }
                            Err(err) => {
                                let status = match err {
                                    nola_llm::LlmError::Status { status, .. } => Some(status),
                                    _ => None,
                                };
                                json!({
                                    "type": "error",
                                    "request_id": request_id,
                                    "error": "text_generation_probe_failed",
                                    "http_status": status
                                })
                            }
                        }
                    }
                }
            }
            _ => {
                let src_name = req
                    .get("source")
                    .and_then(|v| v.as_str())
                    .unwrap_or("open_code");
                let mut candidates = Vec::new();
                if let Some(p) = req.get("path").and_then(|v| v.as_str()) {
                    if let Ok(found) = extract_import_candidates_from_path(p, src_name) {
                        for c in found {
                            candidates.push(candidate_to_mac_import_json(&c, None, None));
                        }
                    }
                }
                json!({
                    "ok": true,
                    "type": "discover",
                    "request_id": request_id,
                    "candidates": candidates
                })
            }
        };
        emit_compact_json_line(&reply);
    }
    Ok(0)
}
