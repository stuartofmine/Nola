// SPDX-License-Identifier: AGPL-3.0-only
//! Web adapter for the Core model probe.

use crate::json_args::JsonValueExt;
use std::time::Instant;

use nola_store::Store;
use crate::model_control::probe::Target;
use serde_json::{json, Value};

use crate::config::load_active_config;
use crate::web_api::infer_model_capabilities;

pub(super) fn run_real_model_connection_probe(store: &Store, suite: &nola_modules::ModulesSuite, body: &Value) -> Value {
    let start = Instant::now();
    let fail = |code: &str| json!({
        "ok":false, "reachable":false, "httpStatus":null, "latencyMs":start.elapsed().as_millis() as u64,
        "error":code, "profile_id":body["profile_id"]
    });
    let Some(id) = body.str_non_empty(&["connection_id"]) else { return fail("missing_probe_target") };
    let Ok(inventory) = super::model_inventory::build_model_connections_inventory(store, suite) else {
        return fail("storage_error");
    };
    let Some(snapshot) = inventory.arr_any(&["connections"]).and_then(|rows|
        rows.iter().find(|s| s["document"]["connection"]["id"] == id))
    else { return fail("invalid_connection") };
    let target = match Target::from_snapshot(body, snapshot) {
        Ok(target) => target,
        Err(code) => return fail(code),
    };
    let endpoint = target.endpoint;
    let binding = &snapshot["probe_credential_bindings"][target.protocol];
    if let Some(account) = target.account {
        if !inventory.arr_any(&["accounts"]).is_some_and(|rows| rows.iter().any(|r|
            r["account"]["id"] == account && r["revision"] == body["account_revision"]))
        {
            return fail("invalid_probe_account");
        }
    }
    let cfg = load_active_config(store);
    let configured = cfg.llm.connections.iter().find(|c| c.id == id);
    if !binding.is_string() || binding != &body["credential_binding"] {
        return fail("invalid_credential_binding");
    }
    let secret = match configured {
        Some(c) if c.endpoint == endpoint => crate::config::resolve_connection_api_key(c),
        Some(_) => return fail("invalid_connection"),
        None => nola_store::Vault::open(crate::config::resolve_vault_path_for_store(store)).ok()
            .and_then(|v| super::model_inventory::vault_key(&v, id, target.account)),
    }.unwrap_or_default();
    if let Err((code, _)) = target.run(store, body, &secret) {
        return fail(code);
    }
    let model = target.model;
    let caps = infer_model_capabilities(model, configured.and_then(|c| c.models.iter()
        .find(|m| m.id == model)).and_then(|m| m.capabilities.as_ref()));
    json!({"ok":true, "reachable":true, "httpStatus":200, "error":null,
        "latencyMs":start.elapsed().as_millis() as u64, "profile_id":body["profile_id"],
        "capabilities":{"toolCalls":caps.tool_calls, "imageInput":caps.image_input,
        "reasoning":caps.reasoning, "samplingParameters":caps.sampling_parameters}})
}
