// SPDX-License-Identifier: AGPL-3.0-only
//! Model endpoint discovery, credential inventory, and managed local model file lifecycle.

use crate::model_control::remote::load_enabled_selection_set;
use crate::json_args::JsonValueExt;
use std::collections::HashSet;

use nola_modules::ModulesSuite;
use nola_store::{Store, Vault};
use nola_types::now_ms;
use serde_json::{json, Value};

use crate::config::{
    connection_has_api_key, load_active_config, resolve_vault_path_for_store,
};
use crate::web_api::infer_model_capabilities;

pub(super) use crate::model_control::local::{
    delete_local_model_installation, enrich_download_status_json, managed_local_models_dir,
};
pub(super) use crate::model_control::remote::build_endpoint_credential_response;

use crate::model_control::connections::{connection_records, normalize_catalog_model_entry};
use crate::model_control::probe::binding;

pub(super) fn reply_model_discovery(
    req: tiny_http::Request, store: &Store, body: &Value, saved_id: Option<&str>, token: Option<&str>,
) {
    use crate::model_control::discovery;
    let cfg = load_active_config(store);
    let refresh = cfg.network_policy.as_deref() != Some("deny");
    let result = if let Some(id) = saved_id {
        let Some(conn) = cfg.connection(id) else {
            return super::reply_err(req, 404, "endpoint_not_found", token);
        };
        discovery::discover(conn, refresh)
    } else {
        let endpoint = body.str_non_empty(&["base_url", "baseURL", "endpoint"]).unwrap_or("").trim();
        let protocol = body.str_non_empty(&["wire_protocol", "wireProtocol", "protocol"]).unwrap_or("chat_completions");
        let mut key = body.str_non_empty(&["api_key", "apiKey"]).unwrap_or("").to_owned();
        let mut headers = std::collections::BTreeMap::new();
        if let Some(conn) = body.str_non_empty(&["endpoint_id", "endpointId", "connection_id"]).and_then(|id| cfg.connection(id)) {
            // Different paths on the same server can belong to different providers.
            if conn.matches_endpoint(endpoint) {
                if key.is_empty() { key = crate::config::resolve_connection_api_key(conn).unwrap_or_default(); }
                headers = conn.headers.clone();
            } else if let Err(code) = conn.validate_endpoint_edit(endpoint, cfg.connection_extras.get(&conn.id), !key.is_empty()) {
                return super::reply_err(req, 400, code, token);
            }
        }
        if let Some(custom) = body.get("headers").and_then(Value::as_object) {
            for (name, value) in custom {
                if let Some(v) = value.as_str().map(str::trim).filter(|v| !v.is_empty() && !name.trim().is_empty()) {
                    headers.insert(name.trim().to_owned(), v.to_owned());
                }
            }
        }
        discovery::fetch_with_headers(endpoint, protocol, &key, &headers, refresh)
    };
    let (status, payload) = match result {
        Ok((_, rows)) => match saved_id.map(|id| discovery::keep(store, id, &rows)).unwrap_or(Ok(0)) {
            Ok(added) => (200, json!({
                "models": rows.iter().map(|row| &row["model_id"]).collect::<Vec<_>>(),
                "catalog": rows, "added": added,
            })),
            Err((code, message)) => (super::code_http_status(code), json!({"ok": false, "error": code, "message": message})),
        },
        Err(err) => {
            let status = if err.contains("empty") || err.contains("invalid") { 400 } else { 502 };
            (status, json!({"ok": false, "error": "model_discovery_failed", "message": err}))
        }
    };
    let _ = super::respond_api_json(req, status, &payload, token);
}

pub(super) fn reply_model_connections(req: tiny_http::Request, store: &Store, suite: &ModulesSuite, token: Option<&str>) {
    match build_model_connections_inventory(store, suite) {
        Ok(inventory) => super::reply_ok(req, &inventory, token),
        Err(_) => super::reply_err(req, 500, "storage_error", token),
    }
}

pub(super) fn build_model_connections_inventory(store: &Store, suite: &ModulesSuite) -> Result<Value, nola_store::StoreError> {
    let cfg = load_active_config(store);
    let default_sel = cfg.llm.default_model.as_ref();
    let mut connections: Vec<Value> = Vec::new();
    let mut selections: Vec<Value> = Vec::new();
    let vault = Vault::open(resolve_vault_path_for_store(store)).ok();
    for rec in connection_records(store, &cfg)? {
        let Some(id) = rec.str_non_empty(&["id"]) else { continue };
        let endpoint = rec.str_or(&["base_url"], "");
        let account = rec.str_non_empty(&["account_id"]);
        let config = cfg.connection(id);
        let configured = config.map(connection_has_api_key)
            .unwrap_or_else(|| vault.as_ref().and_then(|v| vault_key(v, id, account)).is_some());
        let mut protocols: Vec<_> = rec.arr_any(&["protocols"]).into_iter().flatten()
            .filter_map(Value::as_str).filter(|p| !p.is_empty()).collect();
        if protocols.is_empty() { protocols.push("chat_completions"); }
        let mut bindings = serde_json::Map::new();
        if configured || crate::model_control::endpoint::is_local_or_lan_url(endpoint) {
            for &protocol in &protocols {
                bindings.insert(protocol.to_owned(), json!(binding(store, id, endpoint, protocol, configured)));
            }
        }
        let saved = load_enabled_selection_set(store, id);
        let active: HashSet<_> = config.into_iter().flat_map(|conn| conn.models.iter().map(|m| m.id.as_str())).collect();
        let mut keys = HashSet::new();
        let mut models = Vec::new();
        for raw in rec["catalog"].arr_any(&["models"]).into_iter().flatten() {
            let Some(mut row) = normalize_catalog_model_entry(raw, protocols[0]) else { continue };
            let mid = row["model_id"].as_str().unwrap().to_owned();
            let protocol = row.str_or(&["protocol"], protocols[0]);
            let key = format!("{protocol}:{mid}");
            if !keys.insert(key.clone()) { continue; }
            let primary = config.is_none_or(|conn| conn.model_protocol().as_str() == protocol && active.contains(mid.as_str()));
            let caps = infer_model_capabilities(&mid, None);
            if raw.get("modalities").is_none_or(Value::is_null) && caps.image_input {
                row["modalities"] = json!(["text", "image"]);
            }
            if raw.get("reasoning_levels").is_none_or(Value::is_null) {
                row["reasoning_levels"] = json!(caps.supported_reasoning_levels);
            }
            let enabled = saved.as_ref().map_or(primary, |set| set.contains(&key) || set.contains(&mid));
            let selected = enabled && primary && default_sel.is_some_and(|d| d.connection == id && d.model == mid);
            selections.push(json!({"connection_id":id, "catalog_key":key, "enabled":enabled, "selected":selected}));
            models.push(row);
        }
        let source = match rec["source"].as_str() {
            Some("nola") if rec["catalog"]["source"] == "config" => config.and_then(|conn| conn.provider.as_deref()).unwrap_or("config"),
            _ => rec.str_or(&["source"], "custom"),
        };
        // Only public metadata may leave the service.
        connections.push(json!({
            "revision":rec.i64_any(&["revision"]).unwrap_or(1), "hasApiKey":configured,
            "probe_credential_bindings":bindings,
            "document":{"format_version":1,"connection":{
                "id":id, "display_name":rec.str_non_empty(&["display_name"]).unwrap_or(id),
                "base_url":endpoint, "protocols":protocols, "source":source,
                "source_id":rec["source_id"], "account_id":account, "enabled":rec.bool_any(&["enabled"]).unwrap_or(true)
            }, "catalog":{"observed_at_ms":rec["catalog"].i64_any(&["observed_at_ms"]).unwrap_or_else(now_ms),
                "models":models},
            "capability_assessments":rec["capability_assessments"].as_array().cloned().unwrap_or_default()}
        }));
    }

    let mut accounts: Vec<Value> = Vec::new();
    let mut seen_account_ids: HashSet<String> = HashSet::new();
    for rec in suite.list_records::<Value>("model_account")? {
        let Some(id) = rec.str_non_empty(&["id", "account_id"])
        else {
            continue;
        };
        if !seen_account_ids.insert(id.to_string()) {
            continue;
        }
        let rev = rec.i64_any(&["revision"]).unwrap_or(1);
        let display_name = rec.str_any(&["display_name", "name"])
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(id);
        let source = rec.str_or(&["source", "provider"], "custom");
        accounts.push(json!({
            "revision": rev,
            "account": {
                "id": id,
                "display_name": display_name,
                "source": source,
                "state": rec.str_or(&["state"], "connected")
            }
        }));
    }

    Ok(json!({
        "connections": connections,
        "accounts": accounts,
        "selections": selections
    }))
}

pub(super) fn vault_key(vault: &Vault, id: &str, account: Option<&str>) -> Option<String> {
    let read = |key: &str| vault.get_secret(key).ok().flatten().filter(|s| !s.trim().is_empty());
    read(&crate::config::vault_secret_key(id))
        .or_else(|| account.and_then(|aid| read(&format!("model_account_secret:{aid}"))))
}
