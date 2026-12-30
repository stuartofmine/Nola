// SPDX-License-Identifier: AGPL-3.0-only
//! Model endpoint discovery, credential inventory, and managed local model file lifecycle.

use crate::model_control::remote::load_enabled_selection_set;
use crate::json_args::{JsonValueExt};
use std::collections::{BTreeMap, HashSet};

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

use crate::model_control::connections::{config_connection_to_canonical_record, normalize_catalog_model_entry};
use crate::model_control::probe::binding;

pub(super) fn build_model_connections_inventory(store: &Store, suite: &ModulesSuite) -> Value {
    let cfg = load_active_config(store);
    let default_sel = cfg.llm.default_model.as_ref();
    let mut connections: Vec<Value> = Vec::new();
    let mut selections: Vec<Value> = Vec::new();
    let mut records: BTreeMap<String, Value> = suite.list_records::<Value>("model_connection")
        .unwrap_or_default().into_iter().filter_map(|record| {
            Some((record.str_non_empty(&["id"])?.to_owned(), record))
        }).collect();
    let vault = Vault::open(resolve_vault_path_for_store(store)).ok();
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for conn in &cfg.llm.connections {
        if !seen.insert(conn.id.as_str()) { continue; }
        let mut rec = config_connection_to_canonical_record(store, &cfg, conn);
        rec["source"] = json!(conn.provider.as_deref().unwrap_or("config"));
        let configured_count = rec["catalog"]["models"].as_array().map_or(0, Vec::len);
        if let Some(mut saved) = records.remove(&conn.id) {
            // Never attach a catalog or a verification from a different endpoint.
            if saved["base_url"] == conn.endpoint {
                for field in ["display_name", "account_id", "revision", "source", "source_id", "enabled", "capability_assessments"] {
                    if let Some(value) = saved.get_mut(field) { rec[field] = value.take(); }
                }
                if let Some(ts) = saved.pointer("/catalog/observed_at_ms").and_then(Value::as_i64) {
                    rec["catalog"]["observed_at_ms"] = json!(ts);
                }
                if let Some(extra) = saved.pointer_mut("/catalog/models").and_then(Value::as_array_mut) {
                    rec["catalog"]["models"].as_array_mut().unwrap().append(extra);
                }
            }
        }
        entries.push((rec, Some((configured_count, connection_has_api_key(conn)))));
    }
    entries.extend(records.into_values().map(|rec| (rec, None)));

    for (rec, config) in entries {
        let Some(id) = rec.str_non_empty(&["id"]) else { continue };
        let endpoint = rec.str_or(&["base_url"], "");
        let account = rec.str_non_empty(&["account_id"]);
        let configured = config.map(|(_, has_key)| has_key)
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
        let mut keys = HashSet::new();
        let mut models = Vec::new();
        for (index, raw) in rec["catalog"].arr_any(&["models"]).into_iter().flatten().enumerate() {
            let primary = config.is_none_or(|(count, _)| index < count);
            let Some(mut row) = normalize_catalog_model_entry(raw, protocols[0]) else { continue };
            let mid = row["model_id"].as_str().unwrap().to_owned();
            let protocol = raw.str_non_empty(&["protocol"]).unwrap_or(protocols[0]);
            let key = format!("{}:{mid}", crate::model_catalog::wire_protocol(protocol));
            if !keys.insert(key.clone()) { continue; }
            row["protocol"] = json!(protocol);
            let caps = infer_model_capabilities(&mid, None);
            if raw.get("modalities").is_none_or(Value::is_null) && caps.image_input {
                row["modalities"] = json!(["text", "image"]);
            }
            if raw.get("reasoning_levels").is_none_or(Value::is_null) {
                row["reasoning_levels"] = json!(caps.supported_reasoning_levels);
            }
            let image_gen = row.bool_any(&["image_generation", "imageGeneration"]).unwrap_or(caps.image_generation);
            let video_gen = row.bool_any(&["video_generation", "videoGeneration"]).unwrap_or(caps.video_generation);
            row["image_generation"] = json!(image_gen);
            row["imageGeneration"] = json!(image_gen);
            row["video_generation"] = json!(video_gen);
            row["videoGeneration"] = json!(video_gen);
            if raw.get("output_modalities").is_none_or(Value::is_null) {
                row["output_modalities"] = if video_gen { json!(["video"]) } else if image_gen { json!(["text", "image"]) } else { json!(["text"]) };
            }
            if let Some(exec_obj) = row.get_mut("execution_capabilities").and_then(Value::as_object_mut) {
                exec_obj.entry("imageGeneration").or_insert_with(|| json!(image_gen));
                exec_obj.entry("image_generation").or_insert_with(|| json!(image_gen));
                exec_obj.entry("videoGeneration").or_insert_with(|| json!(video_gen));
                exec_obj.entry("video_generation").or_insert_with(|| json!(video_gen));
            }
            let enabled = saved.as_ref().map_or(primary, |set| set.contains(&key) || set.contains(&mid));
            let selected = enabled && primary && default_sel.is_some_and(|d| d.connection == id && d.model == mid);
            selections.push(json!({"connection_id":id, "catalog_key":key, "enabled":enabled, "selected":selected}));
            models.push(row);
        }
        // Only public metadata may leave the service.
        connections.push(json!({
            "revision":rec.i64_any(&["revision"]).unwrap_or(1), "hasApiKey":configured,
            "probe_credential_bindings":bindings,
            "document":{"format_version":1,"connection":{
                "id":id, "display_name":rec.str_non_empty(&["display_name"]).unwrap_or(id),
                "base_url":endpoint, "protocols":protocols, "source":rec.str_or(&["source"], "custom"),
                "source_id":rec["source_id"], "account_id":account, "enabled":rec.bool_any(&["enabled"]).unwrap_or(true)
            }, "catalog":{"observed_at_ms":rec["catalog"].i64_any(&["observed_at_ms"]).unwrap_or_else(now_ms),
                "models":models},
            "capability_assessments":rec["capability_assessments"].as_array().cloned().unwrap_or_default()}
        }));
    }

    let mut accounts: Vec<Value> = Vec::new();
    let mut seen_account_ids: HashSet<String> = HashSet::new();
    for rec in suite.list_records::<Value>("model_account").unwrap_or_default() {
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

    json!({
        "connections": connections,
        "accounts": accounts,
        "selections": selections
    })
}

pub(super) fn vault_key(vault: &Vault, id: &str, account: Option<&str>) -> Option<String> {
    let read = |key: &str| vault.get_secret(key).ok().flatten().filter(|s| !s.trim().is_empty());
    read(&crate::config::vault_secret_key(id))
        .or_else(|| account.and_then(|aid| read(&format!("model_account_secret:{aid}"))))
}
