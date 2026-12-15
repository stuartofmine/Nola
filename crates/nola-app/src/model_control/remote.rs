// SPDX-License-Identifier: Apache-2.0
//! Transport-agnostic remote model catalog, endpoint configuration,
//! credential management, and connection model selection service.

use std::collections::{BTreeMap, HashSet};

use nola_modules::ModulesSuite;
use nola_store::{Store, Vault};
use nola_types::{new_id, ModelCapabilities};
use serde_json::{json, Value};

use crate::config::{
    connection_has_api_key, load_active_config, resolve_vault_path_for_store, save_applied_config,
    vault_secret_key, AppliedConfig, ConnectionConfig, DefaultModelSelection, ModelEntry,
};
use crate::json_args::JsonValueExt;
use crate::web_api::{build_model_profiles_response, infer_model_capabilities};

pub fn bump_endpoint_credential_revision(store: &Store, ep_id: &str) -> i64 {
    let key = format!("endpoint_cred_rev:{ep_id}");
    let prev = store
        .get_kv(&key)
        .ok()
        .flatten()
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let next = prev + 1;
    let _ = store.set_kv(&key, &json!(next));
    next
}

pub fn build_endpoint_credential_response(store: &Store, ep_id: &str) -> Option<Value> {
    let cfg = load_active_config(store);
    let conn = cfg.llm.connections.iter().find(|c| c.id == ep_id)?;
    let wire_proto = conn.model_protocol().as_str();
    let configured = connection_has_api_key(conn);
    let rev = store
        .get_kv(&format!("endpoint_cred_rev:{ep_id}"))
        .ok()
        .flatten()
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let mut expected_revs = serde_json::Map::new();
    let profiles_resp = build_model_profiles_response(store);
    if let Some(arr) = profiles_resp.arr_any(&["profiles"]) {
        for p in arr {
            if p.pointer("/endpoint/id").and_then(|v| v.as_str()) == Some(ep_id) {
                if let Some(pid) = p.str_any(&["id"]) {
                    let prev = p.i64_any(&["revision"]).unwrap_or(1).max(0);
                    expected_revs.insert(pid.to_string(), json!(prev));
                }
            }
        }
    }
    if expected_revs.is_empty() {
        expected_revs.insert(ep_id.to_string(), json!(1));
    }
    Some(json!({
        "ok": true,
        "endpointID": ep_id,
        "endpointId": ep_id,
        "baseURL": conn.endpoint,
        "wireProtocol": wire_proto,
        "hasCredential": configured,
        "credentialRevision": rev,
        "expectedRevisions": Value::Object(expected_revs),
        "configured": configured,
        "hasApiKey": configured
    }))
}

pub(crate) fn load_enabled_selection_set(store: &Store, id: &str) -> Option<HashSet<String>> {
    let selection = store.get_kv(&format!("model_conn_selections:{id}")).ok()??;
    Some(selection.arr_any(&["enabled"])?.iter().filter_map(Value::as_str).map(str::to_owned).collect())
}

/// Only strip an explicit catalog protocol or this connection's id. A provider
/// model name can contain colons, for example a local model's quantization tag.
pub(crate) fn split_model_key<'a>(key: &'a str, connection: &str) -> (Option<&'a str>, &'a str) {
    let key = key.trim();
    if let Some((prefix, model)) = key.split_once(':').filter(|(_, id)| !id.is_empty()) {
        if matches!(prefix, "chat_completions" | "responses" | "siwc_responses" | "anthropic" | "gemini" | "antigravity_acp") {
            return (Some(prefix), model);
        }
    }
    let model = key.strip_prefix(connection).and_then(|s| s.strip_prefix(':'))
        .filter(|id| !id.is_empty()).unwrap_or(key);
    (None, model)
}

/// Apply enabled/selected model changes to a connection in `AppliedConfig`.
/// Shared across WebHost (`POST /api/model-connections`) and Daemon (`configure_connection_models`).
pub fn apply_connection_model_selection(
    cfg: &mut AppliedConfig,
    conn_id: &str,
    enabled_ids: &[String],
    prune_disabled: bool,
    selected_id: Option<&str>,
    auto_select_single_if_unset: bool,
) -> bool {
    let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) else {
        return false;
    };
    let normalized_enabled: Vec<String> = enabled_ids
        .iter()
        .map(|key| split_model_key(key, conn_id).1.to_owned())
        .filter(|m| !m.is_empty())
        .collect();
    if prune_disabled {
        conn.models.retain(|m| normalized_enabled.contains(&m.id));
    }
    for model_id in &normalized_enabled {
        if !conn.models.iter().any(|m| m.id == *model_id) {
            conn.models.push(ModelEntry { id: model_id.clone(), ..Default::default() });
        }
    }
    let effective_sel = selected_id.map(|id| split_model_key(id, conn_id).1).or_else(|| {
        if auto_select_single_if_unset
            && cfg.llm.default_model.is_none()
            && normalized_enabled.len() == 1
        {
            Some(normalized_enabled[0].as_str())
        } else {
            None
        }
    });
    if let Some(model_id) = effective_sel {
        if !model_id.is_empty() && conn.models.iter().any(|m| m.id == model_id) {
            cfg.llm.default_model = Some(DefaultModelSelection {
                connection: conn_id.to_string(),
                model: model_id.to_string(),
            });
        }
    } else if cfg.llm.default_model.as_ref().is_some_and(|d| {
        d.connection == conn_id && !conn.models.iter().any(|m| m.id == d.model)
    }) {
        cfg.llm.default_model = None;
    }
    true
}

/// Canonical `POST /api/model-profiles/catalog/replace` implementation.
pub fn replace_remote_catalog(
    store: &Store,
    suite: &ModulesSuite,
    body: &Value,
) -> Result<Value, (u16, Value)> {
    if let Some(endpoints) = body.arr_any(&["endpoints"]) {
        let mut cfg = load_active_config(store);
        let prev_default = cfg.llm.default_model.clone();
        let prev_conns_full = cfg.llm.connections.clone();
        let prev_conns: BTreeMap<_, _> = cfg
            .llm
            .connections
            .iter()
            .map(|c| {
                (
                    c.id.clone(),
                    (c.api_key.clone(), c.api_key_env.clone(), c.provider.clone()),
                )
            })
            .collect();
        let existing_managed_profile_ids: HashSet<String> = store
            .get_kv("web_model_profiles")
            .ok()
            .flatten()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|p| {
                let has_conn_id = p
                    .str_any(&["connectionId"])
                    .is_some_and(|s| !s.trim().is_empty());
                if has_conn_id {
                    p.pointer("/endpoint/id")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                } else {
                    None
                }
            })
            .collect();
        let managed_record_ids: HashSet<String> = suite
            .list_records::<Value>("model_connection")
            .unwrap_or_default()
            .into_iter()
            .filter_map(|rec| {
                let id = rec
                    .get("id")
                    .or_else(|| rec.pointer("/connection/id"))
                    .and_then(|v| v.as_str())?
                    .to_string();
                let src = rec
                    .get("source")
                    .or_else(|| rec.pointer("/connection/source"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("custom");
                (src != "manual_legacy").then_some(id)
            })
            .collect();
        let is_managed_connection = |c: &ConnectionConfig| -> bool {
            c.id.starts_with("local:")
                || c.provider.as_deref().is_some_and(|p| {
                    !p.is_empty() && p != "manual_legacy" && p != "openai-compatible"
                })
                || managed_record_ids.contains(&c.id)
                || existing_managed_profile_ids.contains(&c.id)
        };

        let mut new_conns = Vec::new();
        let mut new_conn_ids: HashSet<String> = HashSet::new();
        let mut flattened_profiles = Vec::new();
        let mut best_default: Option<(i64, String, String)> = None;

        for (ep_idx, ep) in endpoints.iter().enumerate() {
            let ep_id = ep
                .str_any(&["id"])
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            new_conn_ids.insert(ep_id.clone());
            let ep_name = ep.str_any(&["name"]).unwrap_or(&ep_id).to_string();
            let base_url = ep.str_or(&["baseURL", "url"], "").to_string();
            let wire_proto = ep
                .str_or(&["wireProtocol", "protocol"], "chat_completions")
                .to_string();
            let ep_enabled = ep.bool_any(&["enabled"]).unwrap_or(true);
            let rust_proto = match wire_proto.as_str() {
                "anthropic" => "anthropic",
                "siwc_responses" => "siwc_responses",
                "responses" | "openai_responses" => "openai_responses",
                "gemini" | "google_gemini" => "gemini",
                "antigravity_acp" | "antigravity" | "agy_acp" | "agy" => "antigravity_acp",
                _ => "openai_chat",
            };

            let mut conn_models = Vec::new();
            if let Some(models) = ep.arr_any(&["models"]) {
                for (m_idx, m) in models.iter().enumerate() {
                    let model_name = m.str_or(&["modelName", "modelId"], "").to_string();
                    if model_name.is_empty() {
                        continue;
                    }
                    let prof_id = m
                        .str_any(&["id"])
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("{ep_id}:{model_name}"));
                    let display_name = m
                        .str_any(&["displayName"])
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&model_name)
                        .to_string();
                    let enabled = m.bool_any(&["enabled"]).unwrap_or(true);
                    let priority = m.i64_any(&["priority"]).unwrap_or(50);
                    let caps: Vec<String> = m
                        .arr_any(&["capabilities"])
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(ToString::to_string))
                                .collect()
                        })
                        .unwrap_or_else(|| vec!["chat".into()]);
                    let params = m.get("parameters").cloned().unwrap_or_else(|| json!({}));

                    if ep_enabled && enabled && caps.iter().any(|c| c == "chat") {
                        let replace = best_default
                            .as_ref()
                            .map(|(p, _, _)| priority > *p)
                            .unwrap_or(true);
                        if replace {
                            best_default = Some((priority, ep_id.clone(), model_name.clone()));
                        }
                    }

                    let inferred = infer_model_capabilities(&model_name, None);
                    let persisted_caps = m
                        .get("executionCapabilities")
                        .and_then(|v| v.as_object())
                        .map(|ec| {
                            let reasoning_flag = ec
                                .bool_any(&["reasoning"])
                                .unwrap_or(inferred.reasoning);
                            let supported_levels = m
                                .pointer("/reasoning/efforts")
                                .or_else(|| m.pointer("/reasoning/supportedLevels"))
                                .and_then(|v| v.as_array())
                                .map(|a| {
                                    a.iter()
                                        .filter_map(|x| x.as_str().map(ToString::to_string))
                                        .collect::<Vec<_>>()
                                })
                                .unwrap_or_else(|| {
                                    if reasoning_flag {
                                        vec!["low".into(), "medium".into(), "high".into()]
                                    } else {
                                        Vec::new()
                                    }
                                });
                            let supports_summary = m
                                .pointer("/reasoning/supportsSummary")
                                .and_then(|v| v.as_bool())
                                .unwrap_or(reasoning_flag);
                            ModelCapabilities {
                                tool_calls: ec
                                    .bool_any(&["toolCalls"])
                                    .unwrap_or(inferred.tool_calls),
                                image_input: ec
                                    .bool_any(&["imageInput"])
                                    .unwrap_or(inferred.image_input),
                                native_pdf_input: ec
                                    .bool_any(&["nativePdfInput"])
                                    .unwrap_or(inferred.native_pdf_input),
                                reasoning: reasoning_flag,
                                sampling_parameters: ec
                                    .bool_any(&["samplingParameters"])
                                    .unwrap_or(inferred.sampling_parameters),
                                stream_reasoning: reasoning_flag,
                                supported_reasoning_levels: supported_levels,
                                supports_reasoning_summary: supports_summary,
                            }
                        });
                    let reasoning_effort = m
                        .pointer("/reasoning/defaultPreference")
                        .or_else(|| m.pointer("/reasoning/defaultEffort"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| {
                            !s.is_empty()
                                && !s.eq_ignore_ascii_case("auto")
                                && !s.eq_ignore_ascii_case("default")
                        })
                        .map(ToString::to_string);
                    if ep_enabled && enabled && caps.iter().any(|c| c == "chat") {
                        conn_models.push(ModelEntry {
                            id: model_name.clone(),
                            context_window: params
                                .u64_any(&["maxContextLength"])
                                .map(|n| n as usize)
                                .filter(|&n| n >= 512),
                            compact_threshold_tokens: params
                                .u64_any(&["compactThresholdTokens", "compact_threshold_tokens"])
                                .map(|n| n as usize)
                                .filter(|&n| n >= 1_024),
                            max_output_tokens: params
                                .u64_any(&["maxOutputTokens"])
                                .map(|n| n as usize),
                            temperature: params.get("temperature").and_then(|v| v.as_f64()),
                            top_p: params
                                .get("topP")
                                .or_else(|| params.get("top_p"))
                                .and_then(|v| v.as_f64()),
                            top_k: params
                                .u64_any(&["topK", "top_k"])
                                .filter(|&n| n >= 1)
                                .and_then(|n| u32::try_from(n).ok()),
                            reasoning_effort,
                            capabilities: persisted_caps,
                        });
                    }

                    flattened_profiles.push(json!({
                        "id": prof_id,
                        "profile_id": prof_id,
                        "provider": "openai-compatible",
                        "connectionId": Value::Null,
                        "modelId": model_name,
                        "modelName": model_name,
                        "model_name": model_name,
                        "displayName": display_name,
                        "display_name": display_name,
                        "revision": 2,
                        "enabled": enabled,
                        "selected": false,
                        "priority": priority,
                        "order": m_idx,
                        "capabilities": caps,
                        "executionCapabilities": m.get("executionCapabilities").cloned().unwrap_or_else(|| json!({
                            "toolCalls": inferred.tool_calls,
                            "imageInput": inferred.image_input,
                            "reasoning": inferred.reasoning,
                            "samplingParameters": inferred.sampling_parameters,
                            "samplingRequiresNoReasoning": false,
                            "chatOutputTokenField": "auto"
                        })),
                        "executionCapabilityStatus": "tools_enabled",
                        "reasoning": m.get("reasoning").cloned().unwrap_or_else(|| json!({
                            "control": if inferred.reasoning { "automatic" } else { "unsupported" }
                        })),
                        "parameters": params,
                        "protocol": wire_proto,
                        "endpoint": {
                            "id": ep_id,
                            "name": ep_name,
                            "url": base_url,
                            "baseURL": base_url,
                            "protocol": wire_proto,
                            "wireProtocol": wire_proto,
                            "enabled": ep_enabled,
                            "order": ep_idx
                        }
                    }));
                }
            }

            let (prev_key, prev_env, prev_provider) = prev_conns
                .get(&ep_id)
                .cloned()
                .unwrap_or((None, None, None));
            new_conns.push(ConnectionConfig {
                id: ep_id.clone(),
                endpoint: base_url,
                protocol: Some(rust_proto.into()),
                provider: prev_provider,
                api_key: prev_key,
                api_key_env: prev_env,
                models: conn_models,
            });
            if !ep_name.trim().is_empty() && ep_name != ep_id {
                cfg.connection_extras.entry(ep_id.clone()).or_default().name = Some(ep_name);
            }
        }

        let mut preserved_ids: HashSet<String> = HashSet::new();
        for old_conn in prev_conns_full {
            if !new_conn_ids.contains(&old_conn.id) && is_managed_connection(&old_conn) {
                preserved_ids.insert(old_conn.id.clone());
                new_conn_ids.insert(old_conn.id.clone());
                new_conns.push(old_conn);
            }
        }

        if let Some((_, ref def_conn, ref def_model)) = best_default {
            cfg.llm.default_model = Some(DefaultModelSelection {
                connection: def_conn.clone(),
                model: def_model.clone(),
            });
            for p in &mut flattened_profiles {
                let ep_match =
                    p.pointer("/endpoint/id").and_then(|v| v.as_str()) == Some(def_conn.as_str());
                let m_match = p.str_any(&["modelName"]) == Some(def_model.as_str());
                if ep_match && m_match {
                    p["selected"] = json!(true);
                }
            }
        } else if let Some(ref prev_def) = prev_default {
            if preserved_ids.contains(&prev_def.connection) {
                cfg.llm.default_model = Some(prev_def.clone());
            } else {
                cfg.llm.default_model = None;
            }
        } else {
            cfg.llm.default_model = None;
        }
        cfg.llm.connections = new_conns;
        if let Err(e) = save_applied_config(store, &cfg) {
            return Err((400, json!({"error": e})));
        }
        if let Ok(vault) = Vault::open(resolve_vault_path_for_store(store)) {
            for old_id in prev_conns.keys() {
                if !new_conn_ids.contains(old_id) {
                    let _ = vault.delete_secret(&vault_secret_key(old_id));
                }
            }
        }
        let _ = store.set_kv("web_model_profiles", &Value::Array(flattened_profiles));
    } else if let Some(profiles) = body.get("profiles") {
        let _ = store.set_kv("web_model_profiles", profiles);
    }
    Ok(build_model_profiles_response(store))
}

pub fn update_endpoint_credential(
    store: &Store,
    ep_id: &str,
    action: &str,
    api_key: Option<String>,
) -> Result<Value, (u16, Value)> {
    let mut cfg = load_active_config(store);
    let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == ep_id) else {
        return Err((404, json!({"ok": false, "error": "endpoint_not_found"})));
    };
    conn.api_key_env = None;
    if action == "clear" {
        conn.api_key = None;
    } else {
        conn.api_key = api_key.filter(|s| !s.is_empty());
    }
    if let Some(extras) = cfg.connection_extras.get_mut(ep_id) {
        extras.credential_ref = None;
    }
    if let Err(e) = save_applied_config(store, &cfg) {
        return Err((500, json!({"error": e})));
    }
    bump_endpoint_credential_revision(store, ep_id);
    Ok(build_endpoint_credential_response(store, ep_id)
        .unwrap_or_else(|| json!({"ok": true, "endpointID": ep_id})))
}

pub fn clear_endpoint_credential(store: &Store, ep_id: &str) -> Value {
    let mut cfg = load_active_config(store);
    if let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == ep_id) {
        conn.api_key = None;
        conn.api_key_env = None;
        if let Some(extras) = cfg.connection_extras.get_mut(ep_id) {
            extras.credential_ref = None;
        }
        let _ = save_applied_config(store, &cfg);
        bump_endpoint_credential_revision(store, ep_id);
    }
    build_endpoint_credential_response(store, ep_id).unwrap_or_else(|| {
        json!({
            "ok": true,
            "endpointID": ep_id,
            "endpointId": ep_id,
            "baseURL": "",
            "wireProtocol": "chat_completions",
            "hasCredential": false,
            "credentialRevision": 1,
            "expectedRevisions": { ep_id: 1 },
            "configured": false,
            "hasApiKey": false
        })
    })
}

pub fn update_endpoint_configuration(store: &Store, ep_id: &str, body: &Value) -> Value {
    let new_name = body.str_any(&["name"]).map(ToString::to_string);
    let new_enabled = body.bool_any(&["enabled"]);
    let new_url = body.str_any(&["baseURL", "url"]).map(ToString::to_string);
    let new_proto = body
        .str_any(&["wireProtocol", "protocol"])
        .map(ToString::to_string);
    let mut cfg = load_active_config(store);
    if let Some(conn) = cfg.llm.connections.iter_mut().find(|c| c.id == ep_id) {
        if let Some(ref url) = new_url {
            conn.endpoint = url.clone();
        }
        if let Some(ref proto) = new_proto {
            conn.protocol = Some(match proto.as_str() {
                "anthropic" => "anthropic".into(),
                "siwc_responses" => "siwc_responses".into(),
                "responses" | "openai_responses" => "openai_responses".into(),
                "gemini" | "google_gemini" => "gemini".into(),
                _ => "openai_chat".into(),
            });
        }
        if let Some(ref name) = new_name {
            cfg.connection_extras
                .entry(ep_id.to_string())
                .or_default()
                .name = (!name.trim().is_empty()).then(|| name.trim().to_string());
        }
        if new_enabled == Some(false)
            && cfg
                .llm
                .default_model
                .as_ref()
                .is_some_and(|d| d.connection == ep_id)
        {
            cfg.llm.default_model = None;
        }
        let _ = save_applied_config(store, &cfg);
    }
    if let Ok(Some(Value::Array(mut profiles))) = store.get_kv("web_model_profiles") {
        let mut changed = false;
        for p_val in &mut profiles {
            if p_val.pointer("/endpoint/id").and_then(|v| v.as_str()) == Some(ep_id) {
                changed = true;
                if let Some(ep_obj) = p_val.get_mut("endpoint").and_then(|v| v.as_object_mut()) {
                    if let Some(ref n) = new_name {
                        ep_obj.insert("name".into(), json!(n));
                    }
                    if let Some(en) = new_enabled {
                        ep_obj.insert("enabled".into(), json!(en));
                    }
                    if let Some(ref url) = new_url {
                        ep_obj.insert("baseURL".into(), json!(url));
                        ep_obj.insert("url".into(), json!(url));
                    }
                    if let Some(ref proto) = new_proto {
                        ep_obj.insert("wireProtocol".into(), json!(proto));
                        ep_obj.insert("protocol".into(), json!(proto));
                    }
                }
                if let Some(p_obj) = p_val.as_object_mut() {
                    if let Some(ref proto) = new_proto {
                        p_obj.insert("protocol".into(), json!(proto));
                    }
                    let rev = p_obj.i64_any(&["revision"]).unwrap_or(1);
                    p_obj.insert("revision".into(), json!(rev + 1));
                }
            }
        }
        if changed {
            let _ = store.set_kv("web_model_profiles", &Value::Array(profiles));
        }
    }
    build_model_profiles_response(store)
}
