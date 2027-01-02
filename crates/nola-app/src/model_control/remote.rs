// SPDX-License-Identifier: AGPL-3.0-only
//! Transport-agnostic remote model catalog, endpoint configuration,
//! credential management, and connection model selection service.

use std::collections::{BTreeMap, HashMap, HashSet};

use nola_store::{Store, StoreError};
use serde_json::{json, Value};

use crate::config::{
    load_active_config, open_vault_for_store, prepare_model_edit, KV_APPLIED_CONFIG,
    vault_secret_key, ConnectionConfig, DefaultModelSelection, ModelEntry,
};
use crate::json_args::JsonValueExt;
use crate::web_api::{build_model_profiles_response, infer_model_capabilities};

pub(crate) fn credential_revision(store: &Store, ep_id: &str) -> i64 {
    store.get_kv(&super::edit::credential_key(ep_id)).ok().flatten()
        .and_then(|v| v.as_i64()).unwrap_or(1)
}

// Serialize Web catalog and credential changes, including vault mutations.
static CATALOG_WRITE: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub fn build_endpoint_credential_response(store: &Store, ep_id: &str) -> Option<Value> {
    let cfg = load_active_config(store);
    let conn = cfg.llm.connections.iter().find(|c| c.id == ep_id)?;
    let wire_proto = conn.model_protocol().as_str();
    let configured = conn.credential_is_bound(cfg.connection_extras.get(ep_id));
    let rev = credential_revision(store, ep_id);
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

pub(crate) fn active_chat_profile(p: &Value) -> bool {
    p["endpoint"]["enabled"] != false && p["enabled"] != false
        && p["capabilities"].as_array().is_none_or(|items| items.iter().any(|item| item == "chat"))
}

pub(super) fn catalog_entry(model: &Value, id: &str) -> ModelEntry {
    let params = &model["parameters"];
    let reasoning = &model["reasoning"];
    let capabilities = model.get("executionCapabilities").filter(|v| v.is_object()).map(|flags| {
        let mut caps = infer_model_capabilities(id, None);
        crate::model_catalog::apply_execution_flags(&mut caps, flags);
        caps.supports_reasoning_summary = reasoning.bool_any(&["supportsSummary"]).unwrap_or(caps.reasoning);
        if let Some(levels) = reasoning.arr_any(&["efforts", "supportedLevels"]) {
            caps.supported_reasoning_levels = levels.iter().filter_map(Value::as_str).map(str::to_owned).collect();
        } else if !caps.reasoning {
            caps.supported_reasoning_levels.clear();
        } else if caps.supported_reasoning_levels.is_empty() {
            caps.supported_reasoning_levels = ["low", "medium", "high"].map(str::to_owned).to_vec();
        }
        caps
    });
    ModelEntry {
        id: id.to_owned(),
        context_window: params.u64_any(&["maxContextLength"]).filter(|&n| n >= 512).map(|n| n as usize),
        compact_threshold_tokens: params.u64_any(&["compactThresholdTokens"]).filter(|&n| n >= 1024).map(|n| n as usize),
        max_output_tokens: params.u64_any(&["maxOutputTokens"]).map(|n| n as usize),
        temperature: params["temperature"].as_f64(),
        top_p: params["topP"].as_f64(),
        top_k: params["topK"].as_u64().filter(|&n| n > 0).and_then(|n| n.try_into().ok()),
        presence_penalty: params["presencePenalty"].as_f64(),
        frequency_penalty: params["frequencyPenalty"].as_f64(),
        seed: params["seed"].as_i64(),
        stop_sequences: params["stopSequences"].as_str().filter(|text| !text.is_empty()).map(str::to_owned),
        // Models with budgets name their levels concise, balanced and detailed. A native client keeps the level with the other parameters.
        reasoning_effort: crate::runtime_state::normalize_reasoning_effort(reasoning.str_any(&["defaultPreference", "defaultEffort"]))
            .or_else(|| crate::conversation_model::read_level(params, || serde_json::from_value(reasoning["budgets"].clone()).ok())?),
        thinking_budgets: (reasoning["control"] == "budget").then(|| serde_json::from_value(reasoning["budgets"].clone()).ok()).flatten(),
        chat_output_token_field: capabilities.as_ref().and_then(|caps| caps.chat_output_token_field),
        sampling_requires_no_reasoning: capabilities.as_ref().is_some_and(|caps| caps.sampling_requires_no_reasoning),
        capabilities,
    }
}

const PROFILES: &str = "web_model_profiles";

fn profile_endpoint_valid(endpoint: &str) -> bool {
    url::Url::parse(endpoint).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https") && url.has_host() && url.username().is_empty()
            && url.password().is_none() && url.fragment().is_none()
    })
}

/// A native client can own an endpoint and its credentials without adding
/// a Core connection. Its declared limits still govern the context meter.
/// This projection cannot be used to send a request.
pub(crate) fn native_budget(store: &Store, name: &str) -> Option<nola_types::ModelRouteConfig> {
    let id = name.strip_prefix("configured:").unwrap_or(name);
    let row = store.get_module_record::<Value>("model", id).ok()??;
    let mut route = native_entry(&row)?.declared_route(row["model_name"].as_str()?, false);
    route.connection_id = format!("configured:{id}");
    route.endpoint.clear();
    Some(route)
}

/// The same model with its address. The key comes with the request.
pub(crate) fn native_route(store: &Store, cfg: &crate::config::AppliedConfig, row: &Value) -> Result<nola_types::ModelRouteConfig, String> {
    let (Some(connection), Some(model)) = (native_entry(row), row["model_name"].as_str()) else { return Err("model_not_configured".into()) };
    let mut route = connection.declared_route(model, cfg.network_policy.as_deref() != Some("deny"));
    route.data_tier = nola_store::data_tier::connection_tier(store, &route.connection_id).map_err(|e| e.to_string())?;
    Ok(route)
}

fn native_entry(row: &Value) -> Option<ConnectionConfig> {
    if row["runtime"] != "remote" || row["enabled"] == false || !row["deleted_at_ms"].is_null() { return None; }
    let mut source: Value = serde_json::from_str(row["source_json"].as_str()?).ok()?;
    if source.str_non_empty(&["connectionID"]).is_some() || source["endpointEnabled"] != true
        || source["modelEnabled"] != true || !active_chat_profile(&source) { return None; }
    let model = row.str_non_empty(&["model_name"])?;
    source["parameters"] = serde_json::from_str(row["parameters_json"].as_str().unwrap_or("{}")).ok()?;
    let address = source.str_non_empty(&["baseURL"]).filter(|url| profile_endpoint_valid(url))?;
    Some(ConnectionConfig {
        id: source.str_non_empty(&["endpointID"]).unwrap_or(address).to_owned(),
        endpoint: address.to_owned(),
        protocol: source.str_non_empty(&["wireProtocol"]).map(str::to_owned),
        models: vec![catalog_entry(&source, model)],
        ..Default::default()
    })
}

fn drop_test_page_declarations(rows: &mut Vec<Value>, redeclared: &[(&str, &str, &str)], connection: &str) {
    for (_, model, protocol) in redeclared.iter().filter(|(id, ..)| *id == connection) {
        crate::model_catalog::set_assessment(rows, model, protocol, "user_override", Value::Null);
    }
}

fn valid_key(key: &str) -> bool { !key.is_empty() && key.len() <= 8192 && key.bytes().all(|b| b.is_ascii_graphic()) }

/// Replace only editable endpoints. The revision map covers removals as well as edits.
pub fn replace_remote_catalog(
    store: &Store, body: &Value,
) -> Result<Value, (u16, Value)> {
    use crate::web_api::project_connection_model_profile;
    let invalid = || (400, json!({"error":"invalid_catalog"}));
    let conflict = || (409, json!({"error":"revision_conflict"}));
    let storage = |_| (500, json!({"error":"storage_error"}));
    let _guard = CATALOG_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let endpoints = body["endpoints"].as_array().ok_or_else(invalid)?;
    let expected = body["expectedRevisions"].as_object().ok_or_else(invalid)?;
    let before = store.get_kv(KV_APPLIED_CONFIG).map_err(storage)?;
    let cached = store.get_kv(PROFILES).map_err(storage)?;
    let managed: HashSet<String> = store.with_write_tx(|tx| tx.list_module_record_ids("model_connection"))
        .map_err(storage)?.into_iter().collect();
    let current = build_model_profiles_response(store);
    let editable = current.arr_any(&["profiles"]).into_iter().flatten()
        .filter(|p| p["provider"] == "openai-compatible" && p["connectionId"].is_null());
    let mut revision = 0;
    let mut count = 0;
    let mut shown = HashMap::new();
    let mut listed = HashSet::new();
    for profile in editable {
        let id = profile["id"].as_str().ok_or_else(conflict)?;
        listed.extend(profile["endpoint"]["id"].as_str());
        shown.insert(id, &profile["executionCapabilities"]);
        if expected.get(id) != Some(&profile["revision"]) { return Err(conflict()); }
        revision = revision.max(profile["revision"].as_i64().ok_or_else(conflict)?);
        count += 1;
    }
    if count != expected.len() { return Err(conflict()); }
    let next_revision = revision.checked_add(1).ok_or_else(conflict)?;
    let mut cfg = load_active_config(store);
    let (mut preserved, manual): (Vec<_>, Vec<_>) = std::mem::take(&mut cfg.llm.connections)
        .into_iter().partition(|c| super::connections::is_managed(c, managed.contains(&c.id)));
    let mut previous: BTreeMap<_, _> = manual.into_iter().map(|c| (c.id.clone(), c)).collect();
    let mut changed_models = Vec::new();
    let mut redeclared: Vec<(&str, &str, &str)> = Vec::new();
    let mut profiles = Vec::new();
    let mut profile_ids = HashSet::new();
    let mut best = None;
    let mut rekeyed: Option<&str> = None;
    for (ep_idx, ep) in endpoints.iter().enumerate() {
        let id = ep.str_non_empty(&["id"]).ok_or_else(invalid)?;
        let protocol = ep.str_non_empty(&["wireProtocol"]).and_then(nola_types::ModelProtocol::parse)
            .ok_or_else(invalid)?;
        let mut conn = previous.remove(id).unwrap_or_else(|| ConnectionConfig {
            id: id.into(), endpoint: String::new(), protocol: None, provider: None,
            api_key: None, api_key_env: None, headers: Default::default(), models: Vec::new(),
        });
        if id.starts_with("local:") || managed.contains(id) || preserved.iter().any(|c| c.id == id) {
            return Err(conflict());
        }
        let endpoint = ep.str_non_empty(&["baseURL"]).ok_or_else(invalid)?;
        if !profile_endpoint_valid(endpoint) && conn.endpoint != endpoint { return Err(invalid()); }
        // An address and its key are one edit, so an old key never goes to another server.
        let key = ep.get("apiKey").filter(|key| !key.is_null())
            .map(|key| key.as_str().map(str::trim).filter(|key| valid_key(key)).ok_or((400, json!({"error":"invalid_credential_request"})))).transpose()?;
        let clears = ep["clearApiKey"] == true;
        let changes_key = key.is_some() || clears;
        if changes_key && (key.is_some() && clears || rekeyed.replace(id).is_some()) { return Err(invalid()); }
        conn.validate_endpoint_edit(endpoint, cfg.connection_extras.get(id), changes_key)
            .map_err(|code| (400, json!({"error":code})))?;
        if changes_key {
            conn.api_key = key.map(str::to_owned);
            conn.api_key_env = None;
            if let Some(extras) = cfg.connection_extras.get_mut(id) { extras.credential_ref = None; }
        }
        conn.endpoint = endpoint.into();
        conn.protocol = Some(protocol.as_str().into());
        let before = std::mem::take(&mut conn.models);
        let name = ep.str_non_empty(&["name"]).unwrap_or(id);
        cfg.connection_extras.entry(id.into()).or_default().name = (name != id).then(|| name.to_owned());
        let enabled = ep.bool_any(&["enabled"]).unwrap_or(true);
        let mut names = HashSet::new();
        for (idx, m) in ep["models"].as_array().ok_or_else(invalid)?.iter().enumerate() {
            let mid = m.str_non_empty(&["modelName"]).ok_or_else(invalid)?;
            let pid = m.str_non_empty(&["id"]).ok_or_else(invalid)?;
            if !profile_ids.insert(pid) || !names.insert(mid) { return Err(invalid()); }
            // The test page can declare the same features. What was saved last counts.
            let declared = |raw: &Value| crate::model_catalog::normalize_execution_capabilities(Some(raw), mid);
            if shown.get(pid).is_some_and(|old| m["executionCapabilities"].is_object() && declared(old) != declared(&m["executionCapabilities"])) {
                redeclared.push((id, mid, protocol.as_str()));
            }
            let entry = catalog_entry(m, mid);
            let mut p = project_connection_model_profile(&conn, ep_idx, &entry, idx, None, None, None);
            let display = m.str_non_empty(&["displayName"]).unwrap_or(mid);
            p["id"] = json!(pid);
            p["profile_id"] = json!(pid);
            p["displayName"] = json!(display);
            p["display_name"] = json!(display);
            p["revision"] = json!(next_revision);
            p["endpoint"]["name"] = json!(name);
            p["endpoint"]["enabled"] = json!(enabled);
            for field in ["enabled", "priority", "parameters", "capabilities", "reasoning", "executionCapabilities"] {
                if !m[field].is_null() { p[field] = m[field].clone(); }
            }
            if active_chat_profile(&p) {
                let priority = p["priority"].as_i64().unwrap_or(50);
                if best.as_ref().is_none_or(|(old, _)| priority > *old) {
                    best = Some((priority, DefaultModelSelection { connection: id.into(), model: mid.into() }));
                }
                conn.models.push(entry);
            }
            profiles.push(p);
        }
        changed_models.push((conn.id.clone(), conn.models.iter()
            .filter(|m| before.iter().any(|old| old.id == m.id && json!(old) != json!(m)))
            .map(|m| m.id.clone()).collect::<Vec<_>>()));
        cfg.llm.connections.push(conn);
    }
    // An endpoint without models is in no list, so its absence here is no wish to remove it.
    let (gone, unlisted): (BTreeMap<_, _>, BTreeMap<_, _>) = previous.into_iter().partition(|(id, _)| listed.contains(id.as_str()));
    preserved.extend(unlisted.into_values());
    let removed = gone.into_keys().collect::<Vec<_>>();
    for id in &removed { cfg.connection_extras.remove(id); }
    let preserved_default = cfg.llm.default_model.take().filter(|d| {
        preserved.iter().any(|c| c.id == d.connection)
            || cfg.llm.connections.iter().any(|c| c.id == d.connection && c.models.iter().any(|m| m.id == d.model))
    });
    cfg.llm.default_model = preserved_default.or_else(|| best.map(|(_, sel)| sel));
    cfg.llm.connections.append(&mut preserved);
    // Materialize native selections only for endpoints already managed by the picker.
    // Snapshots read the store, so prepare them before entering the writer transaction.
    let mut selections = Vec::new();
    for conn in cfg.llm.connections.iter().take(endpoints.len()) {
        let key = format!("model_conn_selections:{}", conn.id);
        if let Some(previous) = store.get_kv(&key).map_err(storage)? {
            let mut record = super::connections::config_connection_to_canonical_record(store, &cfg, conn);
            if let Some(rows) = record["capability_assessments"].as_array_mut() { drop_test_page_declarations(rows, &redeclared, &conn.id); }
            let protocol = conn.model_protocol().as_str();
            let keys: Vec<_> = conn.models.iter().map(|m| format!("{protocol}:{}", m.id)).collect();
            let selected = cfg.llm.default_model.as_ref().filter(|d| d.connection == conn.id)
                .map(|d| format!("{protocol}:{}", d.model));
            selections.push((key, previous, record, keys, selected));
        }
    }
    crate::config::validate_config(&cfg).map_err(|e| (400, json!({"error":e})))?;
    let vault = open_vault_for_store(store).map_err(|_| (500, json!({"error":"storage_error"})))?;
    let committed = store.with_write_tx(|tx| {
        if tx.get_kv(KV_APPLIED_CONFIG)? != before || tx.get_kv(PROFILES)? != cached
            || tx.list_module_record_ids("model_connection")?.into_iter().collect::<HashSet<_>>() != managed
        { return Ok(false); }
        for (key, previous, ..) in &selections {
            if tx.get_kv(key)?.as_ref() != Some(previous) { return Ok(false); }
        }
        let now = nola_types::now_ms();
        for (key, previous, record, keys, selected) in &selections {
            super::profiles::synchronize(tx, record, Some(keys), selected.as_deref(), now)?;
            tx.set_kv(key, &json!({"connection_id":record["id"],"enabled":keys,
                "selected_model_id":selected,"updated_at_ms":now,
                "revision":previous["revision"].as_u64().unwrap_or(1).saturating_add(1)}))?;
        }
        for id in redeclared.iter().map(|(id, ..)| *id).collect::<HashSet<_>>() {
            let Some(mut rows) = tx.get_module_record::<Vec<Value>>("model_assessments", id)? else { continue };
            drop_test_page_declarations(&mut rows, &redeclared, id);
            tx.put_module_record("model_assessments", id, &rows)?;
        }
        for (id, models) in &changed_models { super::profiles::touch_profiles(tx, id, models, now)?; }
        for id in &removed {
            super::profiles::remove_connection(tx, id, now)?;
            super::edit::bump_credential_revision(tx, id)?;
        }
        if let Some(id) = rekeyed { super::edit::bump_credential_revision(tx, id)?; }
        let config = prepare_model_edit(&vault, &cfg, before.as_ref(), rekeyed).map_err(StoreError::Other)?;
        tx.set_kv(KV_APPLIED_CONFIG, &config)?;
        tx.set_kv(PROFILES, &Value::Array(profiles))?;
        Ok(true)
    }).map_err(|err| match err {
        StoreError::Conflict(_) => (409, json!({"error":"conflict"})),
        StoreError::Other(code) if code == "invalid_credential_binding" => (400, json!({"error":code})),
        other => storage(other),
    })?;
    if !committed { return Err(conflict()); }
    crate::web_api::invalidate_read_caches(store.instance_id());
    let mut response = build_model_profiles_response(store);
    if !removed.is_empty() {
        // Never retire a secret if another process has already reused its id.
        let cleaned = store.with_write_tx(|tx| {
            let Some(latest) = tx.get_kv(KV_APPLIED_CONFIG)? else { return Ok(false); };
            let Some(routes) = latest.pointer("/llm/connections").and_then(Value::as_array) else { return Ok(false); };
            for id in &removed {
                if !routes.iter().any(|row| row["id"] == *id) {
                    vault.delete_secret(&vault_secret_key(id))?;
                }
            }
            Ok(true)
        });
        response["credentialCleanupPending"] = json!(!matches!(cleaned, Ok(true)));
    }
    Ok(response)
}

pub fn update_endpoint_credential(
    store: &Store, ep_id: &str, body: &Value,
) -> Result<Value, (u16, Value)> {
    let _guard = CATALOG_WRITE.lock().unwrap_or_else(|err| err.into_inner());
    let missing = || (404, json!({"error":"endpoint_not_found"}));
    let failure = |(code, _): (&'static str, String)| match code {
        "conflict" | "revision_conflict" => (409, json!({"error":"revision_conflict"})),
        _ => (500, json!({"error":"storage_error"})),
    };
    let mut edit = super::edit::ModelConfigEdit::load(store, ep_id).map_err(failure)?;
    let profiles = store.get_kv(PROFILES).map_err(|_| (500, json!({"error":"storage_error"})))?;
    let current = build_endpoint_credential_response(store, ep_id).ok_or_else(missing)?;
    if ["baseURL", "wireProtocol", "credentialRevision", "expectedRevisions"].iter()
        .any(|key| body[*key] != current[*key])
    {
        return Err((409, json!({"error":"revision_conflict"})));
    }
    let cfg = &mut edit.cfg;
    let conn = cfg.llm.connections.iter_mut().find(|c| c.id == ep_id).ok_or_else(missing)?;
    conn.api_key = match (body["action"].as_str(), body.get("secret")) {
        (Some("clear"), None) => None,
        (Some("replace"), Some(Value::String(key))) if valid_key(key) => Some(key.clone()),
        _ => return Err((400, json!({"error":"invalid_credential_request"}))),
    };
    conn.api_key_env = None;
    if let Some(extras) = cfg.connection_extras.get_mut(ep_id) { extras.credential_ref = None; }
    edit.commit_checked(store, true, None, |tx| Ok(tx.get_kv(PROFILES)? == profiles)).map_err(failure)?;
    build_endpoint_credential_response(store, ep_id).ok_or_else(missing)
}
