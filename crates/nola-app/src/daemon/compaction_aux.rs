// SPDX-License-Identifier: AGPL-3.0-only
//! Conversation compaction maintenance and auxiliary source/invocation dispatchers.

use crate::json_args::{JsonValueExt, StorageErrExt};
use nola_store::Store;
use nola_types::sha256_hex;
use serde_json::{json, Value};

use super::canonical_json_value;

pub(super) fn aux_owner_key(owner: &Value) -> String {
    sha256_hex(canonical_json_value(owner).to_string().as_bytes())
}

pub(super) fn dispatch_load_auxiliary_source_slot(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let owner = args.val_any(&["local_owner", "owner"])
        .ok_or(("invalid_argument", "missing 'local_owner'".into()))?;
    let scenario = args.str_or(&["scenario"], "default");
    let key = format!("aux_slot:{}:{scenario}", aux_owner_key(owner));
    let found = store
        .get_kv(&key)
        .storage_err()?
        .filter(|v| !v.is_null());
    Ok(found.unwrap_or(Value::Null))
}

pub(super) fn dispatch_auxiliary_invocation(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let cmd = args.get("command").unwrap_or(args);
    let op = cmd.req_str(&["type"], "invalid_argument", "missing auxiliary_invocation command 'type'")?;
    if matches!(op, "observe_source" | "inspect_source") {
        let owner = cmd.get("local_owner").filter(|v| v.is_object())
            .ok_or(("invalid_argument", "missing local_owner".into()))?;
        let obs = if op == "observe_source" { &cmd["observation"] } else { cmd };
        let host = obs.req_str_non_empty(&["source_host_id"], "invalid_argument", "missing source_host_id")?;
        let id = obs.req_str_non_empty(&["operation_id"], "invalid_argument", "missing operation_id")?;
        let owner_hash = aux_owner_key(owner);
        let key = format!("aux_source:{owner_hash}:{host}:{id}");
        if op == "inspect_source" {
            return store.get_kv(&key).storage_err()?
                .ok_or(("not_found", format!("auxiliary source receipt '{id}' not found")));
        }
        let receipt = &obs["receipt"];
        let operation = &receipt["operation"];
        let attempt = &receipt["attempt"];
        let scenario = operation.req_str_non_empty(&["scenario"], "invalid_argument", "missing scenario")?;
        let physical = obs.req_str_non_empty(&["attempt_id"], "invalid_argument", "missing attempt_id")?;
        let revision = operation["revision"].as_u64().filter(|v| *v > 0)
            .ok_or(("invalid_argument", "missing source revision".into()))?;
        if operation["id"] != id || operation["owner"]["source_host_id"] != host
            || operation["owner"]["kind"] != "source_authority" || operation["attempt_id"] != physical
            || receipt["dispatch_permitted"] != false
            || (!attempt.is_null() && (attempt["id"] != physical || attempt["operation_id"] != id
                || attempt["state"] != operation["state"])) {
            return Err(("invalid_argument", "auxiliary source identity mismatch".into()));
        }
        let slot = format!("aux_slot:{owner_hash}:{scenario}");
        let reference = json!({"source_host_id":host,"operation_id":id,"attempt_id":physical});
        // A receipt, its refresh index and its pending slot change together.
        return store.with_write_tx(|tx| {
            if let Some(previous) = tx.get_kv(&key)? {
                let old = &previous["operation"];
                if old["scenario"] != scenario || old["attempt_id"] != physical
                    || old["configuration"] != operation["configuration"] {
                    return Ok(Err(("revision_conflict", "source invocation changed".into())));
                }
                if old["revision"].as_u64().unwrap_or(0) >= revision || crate::auxiliary::terminal(&old["state"]) {
                    return Ok(Ok(previous));
                }
            }
            tx.set_kv(&key, receipt)?;
            if let Some(conv) = owner.str_non_empty(&["conversation_id", "id"]) {
                let index = format!("aux_conv_sources:{conv}");
                let mut refs = tx.get_kv(&index)?.unwrap_or(json!([]));
                if let Some(items) = refs.as_array_mut() {
                    if !items.contains(&reference) {
                        items.push(reference.clone());
                        tx.set_kv(&index, &refs)?;
                    }
                } else {
                    return Err(nola_store::StoreError::Other("invalid auxiliary source index".into()));
                }
            }
            if crate::auxiliary::terminal(&operation["state"]) {
                if tx.get_kv(&slot)?.is_some_and(|v| v["source_host_id"] == host && v["operation_id"] == id) {
                    tx.delete_kv(&slot)?;
                }
            } else {
                let mut pending = reference;
                pending["scenario"] = json!(scenario);
                pending["local_owner"] = owner.clone();
                tx.set_kv(&slot, &pending)?;
            }
            Ok(Ok(receipt.clone()))
        }).storage_err()?;
    }

    let id = cmd.req_str_non_empty(&["operation_id"], "invalid_argument", "missing operation_id")?;
    let key = format!("aux_op:{id}");
    if op == "inspect" {
        return store.get_kv(&key).storage_err()?
            .ok_or(("not_found", format!("auxiliary operation '{id}' not found")));
    }
    store.with_write_tx(|tx| {
        let previous = tx.get_kv(&key)?;
        if op == "admit" {
            if let Some(existing) = previous {
                let operation = &existing["operation"];
                if operation["owner"] != cmd["owner"] || operation["scenario"] != cmd["scenario"]
                    || operation["configuration"] != cmd["configuration"] {
                    return Ok(Err(("revision_conflict", "auxiliary operation changed".into())));
                }
                return Ok(Ok(existing));
            }
            let receipt = json!({
                "operation":{"id":id, "owner":cmd["owner"], "scenario":cmd["scenario"],
                    "configuration":cmd["configuration"], "revision":1, "state":"admitted", "attempts_started":0},
                "attempt":null, "dispatch_permitted":false
            });
            tx.set_kv(&key, &receipt)?;
            return Ok(Ok(receipt));
        }
        let Some(mut receipt) = previous else {
            return Ok(Err(("not_found", format!("auxiliary operation '{id}' not found"))));
        };
        let operation = &receipt["operation"];
        let revision = operation["revision"].as_u64().unwrap_or(0);
        let current = &operation["state"];
        let state = match op {
            "start_attempt" => {
                if current != "admitted" || cmd["expected_revision"] != revision {
                    return Ok(Err(("revision_conflict", "auxiliary attempt no longer admissible".into())));
                }
                let Some(attempt_id) = cmd.str_non_empty(&["attempt_id"]) else {
                    return Ok(Err(("invalid_argument", "missing attempt_id".into())));
                };
                receipt["operation"]["attempts_started"] = json!(1);
                receipt["attempt"] = crate::auxiliary::attempt(attempt_id, id);
                json!("running")
            }
            "cancel" if crate::auxiliary::terminal(current) => return Ok(Ok(receipt)),
            "cancel" => json!("cancelled"),
            "record_receipt" => {
                if current != "running" || receipt["attempt"]["id"] != cmd["attempt_id"]
                    || receipt["attempt"]["revision"] != cmd["expected_attempt_revision"] {
                    return Ok(Err(("revision_conflict", "auxiliary attempt changed".into())));
                }
                if !crate::auxiliary::terminal(&cmd["state"]) {
                    return Ok(Err(("invalid_argument", "invalid attempt state".into())));
                }
                if let Some(usage) = cmd.get("usage").filter(|v| v.is_object()) {
                    receipt["attempt"]["usage"] = usage.clone();
                }
                cmd["state"].clone()
            }
            _ => return Ok(Err(("invalid_argument", format!("unsupported auxiliary_invocation command '{op}'")))),
        };
        if state != "running" && receipt["attempt"].is_object() {
            receipt["attempt"]["state"] = state.clone();
            receipt["attempt"]["revision"] = json!(2);
        }
        receipt["operation"]["revision"] = json!(revision + 1);
        receipt["operation"]["state"] = state;
        // Only the winning caller receives the one-shot dispatch grant.
        receipt["dispatch_permitted"] = json!(false);
        tx.set_kv(&key, &receipt)?;
        receipt["dispatch_permitted"] = json!(op == "start_attempt");
        Ok(Ok(receipt))
    }).storage_err()?
}
