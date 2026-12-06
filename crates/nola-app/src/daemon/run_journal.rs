// SPDX-License-Identifier: Apache-2.0
//! Source submissions, assistant turn/host request journal, terminal seals, and delivery ownership.

use nola_modules::ModulesSuite;
use nola_store::{Store, StoreTx};
use nola_types::{new_id, now_ms, sha256_hex, Session};
use serde_json::{json, Value};
use std::collections::HashSet;

use super::conversation_access;
use super::{canonical_json_value, clear_active_run, lookup_active_run, register_active_run};

fn source_submission_key(identity: &Value) -> String {
    let host = identity
        .get("source_host_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let client = identity
        .get("client_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let conv = identity
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let sub = identity
        .get("submission_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    format!("source_submission:{host}:{client}:{conv}:{sub}")
}

pub(super) fn dispatch_register_source_submission(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let identity = args
        .get("identity")
        .ok_or(("invalid_argument", "missing 'identity'".into()))?;
    let request = args
        .get("request")
        .ok_or(("invalid_argument", "missing 'request'".into()))?;
    let digest = sha256_hex(canonical_json_value(request).to_string().as_bytes());
    let key = source_submission_key(identity);
    if let Ok(Some(existing)) = store.get_kv(&key) {
        if existing.get("request_digest").and_then(|v| v.as_str()) != Some(digest.as_str()) {
            return Err((
                "conflict",
                "source submission identity already registered with a different request digest"
                    .into(),
            ));
        }
        return Ok(json!({
            "receipt": existing,
            "created": false
        }));
    }
    let receipt = json!({
        "protocol_version": 1,
        "identity": identity,
        "request_digest": digest,
        "phase": "bound",
        "admission": Value::Null,
        "rejection_code": Value::Null
    });
    store
        .set_kv(&key, &receipt)
        .map_err(|e| ("storage_error", e.to_string()))?;
    let conv_id = identity
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let sub_id = identity
        .get("submission_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if !conv_id.is_empty() && !sub_id.is_empty() {
        let _ = store.set_kv(
            &format!("source_submission_by_run:{conv_id}:{sub_id}"),
            &json!(key),
        );
    }
    let _ = store.set_kv(&format!("source_submission_req:{digest}"), request);
    Ok(json!({
        "receipt": receipt,
        "created": true
    }))
}

pub(super) fn dispatch_reject_source_submission(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let identity = args
        .get("identity")
        .ok_or(("invalid_argument", "missing 'identity'".into()))?;
    let code = args
        .get("rejection_code")
        .or_else(|| args.get("code"))
        .and_then(|v| v.as_str())
        .unwrap_or("rejected");
    let key = source_submission_key(identity);
    let mut rec = store
        .get_kv(&key)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or(("not_found", "source submission not found".into()))?;
    rec["phase"] = json!("rejected");
    rec["rejection_code"] = json!(code);
    store
        .set_kv(&key, &rec)
        .map_err(|e| ("storage_error", e.to_string()))?;
    Ok(rec)
}

pub(super) fn dispatch_read_source_submission_receipt(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let identity = args
        .get("identity")
        .ok_or(("invalid_argument", "missing 'identity'".into()))?;
    let key = source_submission_key(identity);
    let mut found = store
        .get_kv(&key)
        .map_err(|e| ("storage_error", e.to_string()))?;
    if let Some(ref mut rec) = found {
        if rec.get("admission").is_none_or(|v| v.is_null()) {
            let conv = identity
                .get("conversation_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let sub = identity
                .get("submission_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if let Ok(Some(head)) = store.get_kv(&format!("run_admission_head:{conv}:{sub}")) {
                rec["phase"] = json!("admitted");
                rec["admission"] = head;
                let _ = store.set_kv(&key, rec);
            }
        }
    }
    Ok(found.unwrap_or(Value::Null))
}

const EMPTY_APPLICATIONS_DIGEST: &str =
    "e0aeaeba0c6a61c02edcc186902f9b41dd82835d01b780eb0e479cc513ea66dd";

fn ensure_source_store_epoch(store: &Store) -> String {
    if let Ok(Some(Value::String(ep))) = store.get_kv("source_store_epoch") {
        if !ep.is_empty() {
            return ep;
        }
    }
    let ep = new_id();
    let _ = store.set_kv("source_store_epoch", &json!(ep));
    ep
}

pub(crate) fn journal_identity_value(
    store: &Store,
    conv_id: &str,
    run_id: &str,
    assistant_msg_id: &str,
) -> Value {
    json!({
        "source_store_epoch": ensure_source_store_epoch(store),
        "conversation_id": conv_id,
        "run_id": run_id,
        "assistant_message_id": assistant_msg_id
    })
}

pub(crate) fn publish_journal_part(
    store: &Store,
    run: &mut Value,
    part_id: &str,
    position: u64,
    kind: &str,
    metadata_data: Value,
    bodies: &[(&str, String)],
) -> Value {
    let conv_id = run
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let run_id = run
        .get("run_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let assistant_msg_id = run
        .get("assistant_message_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let identity = run.get("journal_identity").cloned().unwrap_or_else(|| {
        let id = journal_identity_value(store, &conv_id, &run_id, &assistant_msg_id);
        run["journal_identity"] = id.clone();
        id
    });
    store
        .with_write_tx(|tx| {
            Ok(publish_journal_part_in_tx(
                tx,
                identity,
                run,
                part_id,
                position,
                kind,
                metadata_data,
                bodies,
            ))
        })
        .unwrap_or_else(|_| Value::Null)
}

fn publish_journal_part_in_tx(
    tx: &StoreTx<'_>,
    identity: Value,
    run: &mut Value,
    part_id: &str,
    position: u64,
    kind: &str,
    metadata_data: Value,
    bodies: &[(&str, String)],
) -> Value {
    let conv_id = run
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let run_id = run
        .get("run_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let assistant_msg_id = run
        .get("assistant_message_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let jseq = run.get("journal_seq").and_then(|v| v.as_u64()).unwrap_or(0) + 1;
    run["journal_seq"] = json!(jseq);

    let is_final_part = match kind {
        "text" => metadata_data
            .get("is_final")
            .and_then(|v| v.as_bool())
            .unwrap_or(false),
        _ => metadata_data
            .get("state")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s != "running" && s != "pending"),
    };

    let mut body_refs = Vec::new();
    for (field, text) in bodies {
        let content_key = format!("assistant_journal_content:{conv_id}:{run_id}:{part_id}:{field}");
        let digest = sha256_hex(text.as_bytes());
        let root_key = format!(
            "assistant_journal_content_by_root:{conv_id}:{run_id}:{part_id}:{field}:{digest}"
        );
        let payload_val = json!({"text": text});
        let _ = tx.set_kv(&content_key, &payload_val);
        let committed = is_final_part || tx.get_kv(&root_key).ok().flatten()
            .is_some_and(|value| value["committed"] == true);
        let _ = tx.set_kv(&root_key, &json!({"text":text, "committed":committed}));

        // Keep at most 2 rolling intermediate root snapshots during streaming (so any 1-tick-behind
        // UI read still resolves byte-for-byte), and purge stale interim roots when this part finishes.
        let root_tracker_key = format!("{part_id}\0{field}");
        let mut tracked_roots: Vec<String> = run
            .get("journal_recent_roots")
            .and_then(|m| m.get(&root_tracker_key))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if tracked_roots.last().map(String::as_str) != Some(root_key.as_str()) {
            tracked_roots.push(root_key.clone());
        }
        let max_keep = if is_final_part { 1 } else { 2 };
        while tracked_roots.len() > max_keep {
            let old_key = tracked_roots.remove(0);
            if old_key != root_key && !tx.get_kv(&old_key).ok().flatten().is_some_and(|v| v["committed"] == true) {
                let _ = tx.delete_kv(&old_key);
            }
        }
        if !run
            .get("journal_recent_roots")
            .is_some_and(|v| v.is_object())
        {
            run["journal_recent_roots"] = json!({});
        }
        if let Some(map) = run
            .get_mut("journal_recent_roots")
            .and_then(|v| v.as_object_mut())
        {
            map.insert(root_tracker_key, json!(tracked_roots));
        }

        body_refs.push(json!({
            "field": field,
            "content_generation": "1",
            "utf8_bytes": text.len().to_string(),
            "chunk_count": if text.is_empty() { "0" } else { "1" },
            "content_root": digest
        }));
    }
    let head = json!({
        "identity": identity,
        "part_id": part_id,
        "generation": "1",
        "revision": jseq.to_string(),
        "metadata_revision": jseq.to_string(),
        "order_key": {
            "section": "transcript",
            "position": position.to_string()
        },
        "metadata": {
            "kind": kind,
            "data": metadata_data
        },
        "bodies": body_refs
    });
    let part_key = format!("{conv_id}:{run_id}:{part_id}");
    let _ = tx.put_module_record("assistant_journal_part", &part_key, &head);

    let prev_digest = run
        .get("journal_last_digest")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| "0".repeat(64));
    let batch_digest = sha256_hex(canonical_json_value(&head).to_string().as_bytes());
    let record_digest = sha256_hex(format!("{prev_digest}:{jseq}:{batch_digest}").as_bytes());
    run["journal_last_digest"] = json!(record_digest);
    let cursor = json!({
        "identity": identity,
        "sequence": jseq.to_string(),
        "record_digest": record_digest
    });
    let record = json!({
        "header": {
            "protocol_version": 1u16,
            "identity": identity,
            "sequence": jseq.to_string(),
            "previous_record_digest": prev_digest,
            "operation_id": new_id(),
            "source_commit_revision": jseq.to_string(),
            "operation_batch_digest": batch_digest,
            "record_digest": record_digest
        },
        "batch": {
            "part_id": part_id,
            "head": head
        }
    });
    // O(1) indexed per-record write (never O(N^2) read-append-rewrite of a multi-MB JSON array!).
    // During streaming deltas, reuse the active per-part slot so DB size stays O(parts), not O(ticks).
    let record_id = if is_final_part {
        let interim_id = format!("{conv_id}:{run_id}:live:{part_id}");
        let _ = tx.delete_module_record("assistant_journal_record", &interim_id);
        format!("{conv_id}:{run_id}:{jseq:010}")
    } else {
        format!("{conv_id}:{run_id}:live:{part_id}")
    };
    let _ = tx.put_module_record("assistant_journal_record", &record_id, &record);
    let _ = tx.set_kv(&format!("journal_head:{conv_id}:{run_id}"), &cursor);
    if !conv_id.is_empty() {
        let idx_key = format!("journal_heads_by_conv:{conv_id}");
        let mut heads = tx
            .get_kv(&idx_key)
            .ok()
            .flatten()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        if let Some(pos) = heads.iter().position(|h| {
            h.pointer("/identity/run_id").and_then(|v| v.as_str()) == Some(run_id.as_str())
                && h.pointer("/identity/assistant_message_id")
                    .and_then(|v| v.as_str())
                    == Some(assistant_msg_id.as_str())
        }) {
            heads[pos] = cursor.clone();
        } else {
            heads.push(cursor.clone());
        }
        let _ = tx.set_kv(&idx_key, &Value::Array(heads));
    }
    cursor
}

pub(crate) fn build_and_store_terminal_seal(
    store: &Store,
    run: &Value,
    text_part_id: &str,
) -> Value {
    let conv_id = run
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let run_id = run.get("run_id").and_then(|v| v.as_str()).unwrap_or("");
    let assistant_msg_id = run
        .get("assistant_message_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let session_id = run
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or(conv_id);
    let identity = run
        .get("journal_identity")
        .cloned()
        .unwrap_or_else(|| journal_identity_value(store, conv_id, run_id, assistant_msg_id));
    let admission = store
        .get_kv(&format!("run_admission_head:{conv_id}:{run_id}"))
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            json!({
                "identity": identity,
                "sequence": "1",
                "record_digest": sha256_hex(format!("admit:{conv_id}:{run_id}").as_bytes())
            })
        });
    let seq = run.get("sequence").and_then(|v| v.as_u64()).unwrap_or(1);
    let completed_at_ms = now_ms();
    let status = run
        .get("status")
        .and_then(|v| v.as_str())
        .unwrap_or("completed");
    let value = match status {
        "failed" => json!({
            "kind": "failed",
            "error_ref": run
                .pointer("/error/code")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or("run_failed"),
            "observed_effect_refs": [],
            "unknown_effect_refs": []
        }),
        "cancelled" if run["blocked_model_effect"].is_string() => json!({
            "kind": "blocked", "reason": {"code": "model_stop_unconfirmed", "detail": Value::Null},
            "blocking_fact_refs": [run["blocked_model_effect"]], "resolution_condition": "verify_provider_outcome"
        }),
        "cancelled" => json!({
            "kind": "cancelled",
            "cancellation_id": run
                .get("cancellation_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(run_id),
            "observed_effect_refs": [],
            "unknown_effect_refs": []
        }),
        "incomplete" => json!({
            "kind": "incomplete",
            "reason": {
                "code": "incomplete",
                "detail": Value::Null
            },
            "remaining_requirement_refs": ["incomplete"],
            "obligation_refs": []
        }),
        _ => json!({
            "kind": "answered",
            "answer_part_refs": [text_part_id]
        }),
    };
    let result = json!({
        "result_id": new_id(),
        "run_id": run_id,
        "conversation_id": conv_id,
        "originating_submission_id": run_id,
        "input": {
            "watermark": "0",
            "applications_digest": EMPTY_APPLICATIONS_DIGEST
        },
        "decided_at_revision": seq.to_string(),
        "decision_event_cursor": seq.to_string(),
        "requirement_revision": "0",
        "evidence_frontier": seq.to_string(),
        "value": value
    });
    let result_digest = sha256_hex(canonical_json_value(&result).to_string().as_bytes());
    let head = store
        .get_kv(&format!("journal_head:{conv_id}:{run_id}"))
        .ok()
        .flatten()
        .unwrap_or_else(|| {
            json!({
                "identity": identity,
                "sequence": "1",
                "record_digest": sha256_hex(format!("head:{conv_id}:{run_id}").as_bytes())
            })
        });
    let manifest_entry = json!({
        "kind": "assistant",
        "through": head,
        "ordinal": 1i64,
        "created_at_ms": run.get("created_at_ms").and_then(|v| v.as_i64()).unwrap_or(completed_at_ms),
        "state": "completed",
        "completed_at_ms": completed_at_ms
    });
    let manifest_digest = sha256_hex(canonical_json_value(&manifest_entry).to_string().as_bytes());
    let transition_id = new_id();
    let seal_digest = sha256_hex(
        format!("{conv_id}:{run_id}:{result_digest}:{manifest_digest}:{transition_id}").as_bytes(),
    );
    let seal = json!({
        "protocol_version": 1u16,
        "admission": admission,
        "identity": identity,
        "core_session_id": session_id,
        "transition_id": transition_id,
        "checkpoint_revision": "1",
        "core_revision": seq.to_string(),
        "event_cursor": seq.to_string(),
        "result": result,
        "result_digest": result_digest,
        "completed_at_ms": completed_at_ms,
        "entry_count": "1",
        "heads_count": "1",
        "child_receipt_count": "0",
        "manifest_digest": manifest_digest,
        "seal_digest": seal_digest
    });
    let _ = store.set_kv(&format!("run_terminal_seal:{conv_id}:{run_id}"), &seal);
    let canonical_terminal = json!({
        "conversation_id": conv_id,
        "run_id": run_id,
        "assistant_message_id": assistant_msg_id,
        "status": "sealed",
        "result": result,
        "result_digest": result_digest,
        "completed_at_ms": completed_at_ms
    });
    let _ = store.set_kv(&format!("run_terminal:{run_id}"), &canonical_terminal);
    if !conv_id.is_empty() && !run_id.is_empty() {
        let exact_key = format!("exact_run_invocation:{conv_id}:{run_id}");
        if let Ok(Some(mut exact)) = store.get_kv(&exact_key) {
            if let Some(obj) = exact.as_object_mut() {
                obj.insert("status".into(), json!("sealed"));
            }
            let _ = store.set_kv(&exact_key, &exact);
        }
    }
    if !conv_id.is_empty()
        && lookup_active_run(store, conv_id)
            .and_then(|ar| {
                ar.get("run_id")
                    .and_then(|v| v.as_str())
                    .map(|r| r == run_id)
            })
            .unwrap_or(false)
    {
        clear_active_run(store, conv_id);
        let _ = store.set_kv(&format!("active_run:{conv_id}"), &Value::Null);
    }
    let _ = store.set_kv(
        &format!("run_terminal_manifest:{conv_id}:{run_id}"),
        &json!([manifest_entry]),
    );
    if let Some(occ_id) = run
        .get("automation_occurrence_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        let akey = format!("automation_exec_state:{occ_id}");
        let mut obs = store
            .get_kv(&akey)
            .ok()
            .flatten()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        obs.insert("terminal".into(), seal.clone());
        let _ = store.set_kv(&akey, &Value::Object(obs));
    }
    seal
}

/// Complete exactly one model round when every call from that round has a result.
/// The request journal supplies call order and preserves the full provider context,
/// including conversations admitted before round bookkeeping was added.
fn finish_device_tool(run: &mut Value, result: Value) -> Result<(), (&'static str, String)> {
    let results = run
        .as_object_mut()
        .ok_or(("storage_error", "Invalid committed run".into()))?
        .entry("completed_tools")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or(("storage_error", "Invalid tool result history".into()))?;
    results.push(result);
    let Some(requests) = run["requests"].as_array() else {
        return Ok(());
    };
    let Some(model_at) = requests
        .iter()
        .rposition(|r| r["payload"]["type"] == "model_stream")
    else {
        return Ok(());
    };
    let previous = &requests[model_at];
    let mut calls = Vec::new();
    let mut outputs = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let Some(finished) = run["completed_tools"].as_array() else {
        return Err(("storage_error", "Invalid tool result history".into()));
    };
    let start = run["round_tool_offset"].as_u64().unwrap_or_default() as usize;
    for request in &requests[model_at + 1..] {
        let tool = &request["payload"];
        if !matches!(
            tool["type"].as_str(),
            Some("execute_tool" | "request_permission")
        ) {
            continue;
        }
        let Some(id) = tool["call_id"].as_str() else {
            continue;
        };
        if !seen.insert(id) {
            continue;
        }
        let Some(result) = finished.iter().skip(start).find(|r| r["call_id"] == id) else {
            return Ok(());
        };
        let name = &result["name"];
        let output = &result["output"];
        let data = if output["contract"] == "nola.tool_result.v1" {
            &output["data"]
        } else {
            output
        };
        calls.push(
            json!({"type":"tool_call","call_id":id,"name":name,"arguments":result["arguments"]}),
        );
        outputs.push(json!({"type":"tool_result","call_id":id,"name":name,"output":data,"is_error":result["is_error"]}));
    }
    if calls.is_empty() {
        return Ok(());
    }
    let mut payload = previous["payload"].clone();
    let Some(messages) = payload["messages"].as_array_mut() else {
        return Ok(());
    };
    if let Some(items) = run["round_assistant_items"].as_array() {
        messages.extend(
            items
                .iter()
                .filter(|i| {
                    i["type"] == "message"
                        && i["role"] == "assistant"
                        && i["content"].as_str().is_some_and(|s| !s.is_empty())
                })
                .cloned(),
        );
    }
    messages.extend(calls);
    messages.extend(outputs);
    let next = json!({
        "request_id": new_id(), "attempt_id": new_id(), "attempt_started": false,
        "delegated_invocation_id": previous["delegated_invocation_id"], "effect_id": new_id(),
        "host_id": previous["host_id"], "session_id": previous["session_id"],
        "turn_id": previous["turn_id"], "catalog_revision": previous["catalog_revision"],
        "availability_epoch": previous["availability_epoch"], "lease_id": null, "delivery": null,
        "payload": payload
    });
    run["requests"]
        .as_array_mut()
        .ok_or(("storage_error", "Missing committed request queue".into()))?
        .push(next);
    Ok(())
}

fn enqueue_approved_tool(
    run: &mut Value,
    call_id: &str,
    name: &str,
    arguments: &Value,
    grant: &Value,
) -> Result<(), (&'static str, String)> {
    let profile = run
        .pointer("/core_config/permission_profile")
        .and_then(Value::as_str)
        .filter(|s| matches!(*s, "workspace_auto" | "cautious" | "allow_all"))
        .unwrap_or("workspace_auto");
    let request = json!({
        "request_id":new_id(), "attempt_id":new_id(), "effect_id":new_id(),
        "delegated_invocation_id":null, "host_id":run["host_id"], "lease_id":null,
        "session_id":run["session_id"], "turn_id":run["turn_id"], "catalog_revision":1,
        "availability_epoch":1, "delivery":null, "payload":{
            "type":"execute_tool", "call_id":call_id, "capability_id":name, "tool_name":name,
            "permission_profile":profile, "arguments":arguments,
            "input":arguments.as_object().cloned().unwrap_or_default(), "grant":grant
        }
    });
    run["active_tool_call_id"] = json!(call_id);
    run["tool_parts"][call_id] = json!({"name":name,"arguments":arguments});
    run["requests"]
        .as_array_mut()
        .ok_or(("invalid_state", "Missing committed request queue".into()))?
        .push(request);
    Ok(())
}

/// Both native permission receipts and user submissions resolve the same pending call.
fn resolve_tool_permission(
    store: &Store,
    run: &mut Value,
    envelope: &Value,
) -> Result<Option<(String, Value)>, (&'static str, String)> {
    let Some(id) = envelope
        .get("request_id")
        .or_else(|| envelope.get("permission_request_id"))
        .and_then(Value::as_str)
    else {
        return Err(("invalid_argument", "Missing permission request ID".into()));
    };
    let pending = run["pending_permissions"]
        .as_array_mut()
        .ok_or(("invalid_state", "Missing permission queue".into()))?;
    let Some(index) = pending
        .iter()
        .position(|p| p["request_id"] == id || p["permission_request_id"] == id)
    else {
        return Ok(None); // Already resolved, including by another device.
    };
    let pending = pending.remove(index);
    let resolution = envelope.get("resolution").unwrap_or(envelope);
    let decision = resolution
        .get("decision")
        .or_else(|| resolution.get("kind"))
        .or_else(|| resolution.get("outcome"))
        .and_then(Value::as_str);
    if let Some(host_id) = pending["host_request_id"].as_str() {
        let consumed = run["consumed_request_ids"]
            .as_array_mut()
            .ok_or(("invalid_state", "Missing consumed request IDs".into()))?;
        if !consumed.iter().any(|request| request == host_id) {
            consumed.push(json!(host_id));
        }
    }
    run["permission_projection_revision"] =
        json!(run["permission_projection_revision"].as_u64().unwrap_or(1) + 1);
    run["turn_status"] = if run["pending_permissions"]
        .as_array()
        .is_some_and(|p| !p.is_empty())
    {
        json!("awaiting_permission")
    } else {
        json!("running")
    };
    let name = pending["capability_id"].as_str().ok_or((
        "invalid_state",
        "Permission request has no capability".into(),
    ))?;
    let call = pending["call_id"]
        .as_str()
        .ok_or(("invalid_state", "Permission request has no call".into()))?;
    let groups =
        conversation_access::blocked(store, run["conversation_id"].as_str().unwrap_or_default())?;
    let decision_lc = decision.map(|d| d.trim().to_ascii_lowercase());
    let is_allowed = matches!(
        decision_lc.as_deref(),
        Some(
            "allow_once"
                | "allow_conversation"
                | "allow_session"
                | "allow_always"
                | "allow"
                | "approve"
                | "approved"
        )
    );
    if !is_allowed || conversation_access::tool_blocked(&groups, name) {
        record_device_tool_denial(run, call, name, &pending["arguments"])?;
        return Ok(None);
    }
    enqueue_approved_tool(run, call, name, &pending["arguments"], &resolution["grant"])?;
    if decision_lc.as_deref() == Some("allow_always") {
        let conv_id = run["conversation_id"].as_str().unwrap_or_default();
        let ws = store
            .get_session(conv_id)
            .ok()
            .flatten()
            .map(|s| std::path::PathBuf::from(&s.workspace_root))
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        crate::web_api::persist_always_allow_rule(store, &ws, name, &pending["arguments"]);
        let _ = nola_engine::policy::persist_session_target_approval(
            store,
            conv_id,
            &ws,
            name,
            &pending["arguments"],
        );
    }
    let is_session_scope = matches!(
        decision_lc.as_deref(),
        Some("allow_conversation" | "allow_session" | "allow_always")
    );
    Ok(is_session_scope.then(|| {
        let resource = pending["resource"].as_str().unwrap_or_default();
        (format!("{name}:{resource}"), resolution["grant"].clone())
    }))
}

fn persist_run_response(
    store: &Store,
    key: &str,
    run: &Value,
    grant: Option<(String, Value)>,
) -> Result<(), (&'static str, String)> {
    let result = match grant {
        None => store.set_kv(key, run),
        Some((resource, permission)) => {
            let grants_key = format!(
                "conv_tool_grants:{}",
                run["conversation_id"].as_str().unwrap_or_default()
            );
            store.with_write_tx(|tx| {
                let mut grants = tx.get_kv(&grants_key)?.unwrap_or_else(|| json!({}));
                let map = grants.as_object_mut().ok_or_else(|| {
                    nola_store::StoreError::Other("Invalid conversation grant record".into())
                })?;
                map.insert(resource, permission);
                tx.set_kv(&grants_key, &grants)?;
                tx.set_kv(key, run)
            })
        }
    };
    result.map_err(|e| ("storage_error", e.to_string()))
}

fn record_device_tool_denial(
    run: &mut Value,
    call_id: &str,
    name: &str,
    arguments: &Value,
) -> Result<(), (&'static str, String)> {
    finish_device_tool(
        run,
        json!({
            "id": call_id, "call_id": call_id, "name": name, "arguments": arguments,
            "is_error": true, "summary": "Permission denied", "output": {"error":"permission_denied"}
        }),
    )
}

fn build_model_stream_payload(
    core_config: &Value,
    messages: Value,
    assistant_msg_id: &str,
) -> Value {
    let tools = core_config
        .get("tools")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let cap = core_config.pointer("/turn_identity/model_capability");
    let native_tool_calls = cap
        .and_then(|c| c.get("native_tool_calls"))
        .and_then(|v| v.as_bool())
        .unwrap_or(!tools.is_empty());
    let parallel_tool_calls = cap
        .and_then(|c| c.get("parallel_tool_calls"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let reasoning = cap
        .and_then(|c| c.get("reasoning"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let prompt_cache = cap
        .and_then(|c| c.get("prompt_cache"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let stream_text = cap
        .and_then(|c| c.get("stream_text"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let stream_reasoning = cap
        .and_then(|c| c.get("stream_reasoning"))
        .and_then(|v| v.as_bool())
        .unwrap_or(stream_text);
    let stream_tool_calls = cap
        .and_then(|c| c.get("stream_tool_calls"))
        .and_then(|v| v.as_bool())
        .unwrap_or(native_tool_calls && stream_text);
    let context_window_tokens = nola_types::resolve_context_window(
        core_config
            .pointer("/context_window/context_window_tokens")
            .or_else(|| core_config.get("context_window_tokens"))
            .and_then(|v| v.as_u64())
            .map(|v| v as usize),
    )
    .max(1_024) as u64;
    let effective_max_output_tokens = core_config
        .pointer("/turn_identity/model_capability/max_output_tokens")
        .or_else(|| core_config.pointer("/context_window/reserved_output_tokens"))
        .or_else(|| core_config.get("max_output_tokens"))
        .or_else(|| core_config.get("max_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(4_096)
        .clamp(64, 1_000_000);
    let prompt_token_limit = context_window_tokens
        .saturating_sub(effective_max_output_tokens)
        .max(512);
    let stable_prefix_digest = core_config
        .pointer("/turn_identity/prompt/stable_prefix_digest")
        .cloned()
        .unwrap_or(Value::Null);
    let mut full_messages: Vec<Value> = core_config
        .get("initial_items")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if let Some(arr) = messages.as_array() {
        for m in arr {
            let mut item = m.clone();
            if let Some(obj) = item.as_object_mut() {
                obj.entry("type".to_string())
                    .or_insert_with(|| json!("message"));
            }
            full_messages.push(item);
        }
    }
    json!({
        "type": "model_stream",
        "model": core_config.get("model").cloned().unwrap_or_else(|| json!("default")),
        "messages": full_messages,
        "tools": tools,
        "text_part_id": format!("{assistant_msg_id}:text"),
        "reasoning_part_id": format!("{assistant_msg_id}:reasoning"),
        "settings": {
            "context_window_tokens": context_window_tokens,
            "prompt_token_limit": prompt_token_limit,
            "model_prefix_digest": stable_prefix_digest,
            "model_invocation_plan": {
                "effective_max_output_tokens": effective_max_output_tokens,
                "native_tool_calls": native_tool_calls,
                "parallel_tool_calls": parallel_tool_calls,
                "reasoning": reasoning,
                "prompt_cache": prompt_cache,
                "stream_text": stream_text,
                "stream_reasoning": stream_reasoning,
                "stream_tool_calls": stream_tool_calls
            }
        }
    })
}

pub(super) fn dispatch_begin_assistant_turn(
    store: &Store,
    suite: &ModulesSuite,
    _cmd_type: &str,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let conv_id = input
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
    let core_config = input
        .get("core_config")
        .ok_or(("invalid_command", "missing 'core_config'".into()))?;
    if let Some(cfg_obj) = core_config.as_object() {
        const ALLOWED_CORE_CONFIG_FIELDS: &[&str] = &[
            "session_id",
            "turn_identity",
            "context_window",
            "max_steps",
            "max_tool_calls",
            "max_input_tokens",
            "max_output_tokens",
            "max_tokens",
            "temperature",
            "top_p",
            "reasoning_effort",
            "reasoning_selection",
            "reasoning_tier",
            "permission_profile",
            "permission_rules",
            "initial_items",
            "automation_execution_spec",
            "system_prompt",
            "model_id",
            "model",
            "provider",
            "wire_protocol",
            "host_catalog",
            "tools",
            "context_components",
            "discloses_to_cloud",
            "budget",
            "limits",
            "timeout_ms",
            "stream",
            "metadata",
            "memory_policy",
            "compaction_policy",
            "execution_policy",
            "policy",
            "skills",
            "data_sources",
            "workspace_root",
            "locale",
            "language",
        ];
        for key in cfg_obj.keys() {
            if !ALLOWED_CORE_CONFIG_FIELDS.contains(&key.as_str()) {
                return Err((
                    "invalid_command",
                    format!("invalid core_config: unknown field `{key}`"),
                ));
            }
        }
    }
    let submission = input
        .get("submission")
        .ok_or(("invalid_command", "missing 'submission'".into()))?;
    let run_id = submission
        .get("submission_id")
        .or_else(|| input.get("run_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let user_msg_id = input
        .get("user_message_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("{run_id}:user"));
    let assistant_msg_id = input
        .get("assistant_message_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("{run_id}:assistant"));
    let user_text = input
        .get("user_text")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let created_at_ms = input
        .get("created_at_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(now_ms);
    let conv_title = input
        .get("conversation_title")
        .and_then(|v| v.as_str())
        .unwrap_or("Conversation");

    if store.get_session(conv_id).ok().flatten().is_none() {
        let sess = Session {
            id: conv_id.to_string(),
            title: conv_title.to_string(),
            workspace_root: suite.workspace_root.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms,
            updated_at_ms: created_at_ms,
        };
        store
            .upsert_session(&sess)
            .map_err(|e| ("storage_error", e.to_string()))?;
    }
    let _ = store.append_event(
        conv_id,
        "user_message",
        json!({
            "id": user_msg_id,
            "role": "user",
            "content": user_text,
            "created_at_ms": created_at_ms
        }),
        50_000,
    );

    let inv_digest = sha256_hex(canonical_json_value(core_config).to_string().as_bytes());
    let host_catalog = core_config.get("host_catalog");
    let host_id = host_catalog
        .and_then(|h| h.get("host_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("local-host");
    let catalog_rev = host_catalog
        .and_then(|h| h.get("revision"))
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let availability_epoch = host_catalog
        .and_then(|h| h.get("availability_epoch"))
        .and_then(|v| v.as_i64())
        .unwrap_or(1);
    let session_id = core_config
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or(conv_id);
    let turn_id = run_id.clone();
    let req_id = new_id();
    let attempt_id = new_id();
    let effect_id = new_id();
    let initial_request = json!({
        "request_id": req_id,
        "attempt_id": attempt_id,
        "attempt_started": false,
        "delegated_invocation_id": Value::Null,
        "effect_id": effect_id,
        "host_id": host_id,
        "lease_id": Value::Null,
        "session_id": session_id,
        "turn_id": turn_id,
        "catalog_revision": catalog_rev,
        "availability_epoch": availability_epoch,
        "delivery": Value::Null,
        "payload": build_model_stream_payload(
            core_config,
            json!([{"role": "user", "content": user_text}]),
            &assistant_msg_id,
        )
    });
    let journal_id = journal_identity_value(store, conv_id, &run_id, &assistant_msg_id);
    let admission_digest = sha256_hex(
        format!("admission:{conv_id}:{run_id}:{user_msg_id}:{assistant_msg_id}").as_bytes(),
    );
    let admission_cursor = json!({
        "identity": journal_id,
        "sequence": "1",
        "record_digest": admission_digest
    });
    let admission_record = json!({
        "sequence": "1",
        "identity": journal_id,
        "user_message_id": user_msg_id,
        "assistant_message_id": assistant_msg_id,
        "user_text": user_text,
        "created_at_ms": created_at_ms,
        "record_digest": admission_digest
    });
    let _ = store.set_kv(
        &format!("run_admission_head:{conv_id}:{run_id}"),
        &admission_cursor,
    );
    let _ = store.set_kv(
        &format!("run_admissions:{conv_id}:{run_id}"),
        &json!([admission_record]),
    );
    if let Ok(Some(Value::String(sub_key))) =
        store.get_kv(&format!("source_submission_by_run:{conv_id}:{run_id}"))
    {
        if let Ok(Some(mut sub_rec)) = store.get_kv(&sub_key) {
            sub_rec["phase"] = json!("admitted");
            sub_rec["admission"] = admission_cursor.clone();
            let _ = store.set_kv(&sub_key, &sub_rec);
        }
    }

    let mut host_invocation = core_config
        .pointer("/turn_identity/host_invocation")
        .cloned()
        .unwrap_or_else(|| json!({"version": 1}));
    if let Some(obj) = host_invocation.as_object_mut() {
        obj.entry("version".to_string()).or_insert(json!(1));
    }
    let mut context_budget = core_config
        .get("context_window")
        .cloned()
        .unwrap_or_else(|| json!({}));
    if let Some(cb) = context_budget.as_object_mut() {
        let win = cb
            .get("context_window_tokens")
            .and_then(|v| v.as_i64())
            .unwrap_or(nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS as i64);
        let res = cb.get("reserved_output_tokens").and_then(|v| v.as_i64()).unwrap_or(4_096);
        let lim = (win - res).max(1_024);
        cb.entry("context_window_tokens".to_string()).or_insert(json!(win));
        cb.entry("reserved_output_tokens".to_string()).or_insert(json!(res));
        cb.entry("prompt_token_limit".to_string()).or_insert(json!(lim));
        cb.entry("auto_compact_tokens".to_string()).or_insert(json!((lim * 80) / 100));
        cb.entry("compaction_target_tokens".to_string()).or_insert(json!((lim * 50) / 100));
        cb.entry("auto_compact_percent".to_string()).or_insert(json!(80));
        cb.entry("compaction_target_percent".to_string()).or_insert(json!(50));
    }
    let remote_tool_plan = input
        .get("remote_tool_plan")
        .cloned()
        .unwrap_or(Value::Null);
    let checkpoint_sha256 = sha256_hex(format!("ckpt:{conv_id}:{run_id}:{inv_digest}").as_bytes());
    let _ = store.set_kv(
        &format!("exact_run_invocation:{conv_id}:{run_id}"),
        &json!({
            "conversation_id": conv_id,
            "run_id": run_id,
            "assistant_message_id": assistant_msg_id,
            "invocation_config_digest": inv_digest,
            "status": "running",
            "core_session_id": session_id,
            "host_invocation": host_invocation,
            "context_budget": context_budget,
            "checkpoint_sha256": checkpoint_sha256,
            "checkpoint_revision": 1,
            "checkpoint_event_cursor": 1,
            "remote_tool_plan": remote_tool_plan
        }),
    );

    let automation_occ_id = args
        .pointer("/lease/occurrence_id")
        .or_else(|| input.pointer("/lease/occurrence_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    if let Some(ref occ_id) = automation_occ_id {
        let def_rev = args
            .pointer("/lease/definition_revision")
            .or_else(|| input.pointer("/lease/definition_revision"))
            .and_then(|v| v.as_i64())
            .unwrap_or(1);
        let akey = format!("automation_exec_state:{occ_id}");
        let mut obs = store
            .get_kv(&akey)
            .ok()
            .flatten()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        obs.insert(
            "binding".into(),
            json!({
                "occurrence_id": occ_id,
                "definition_revision": def_rev,
                "conversation_id": conv_id,
                "run_id": run_id,
                "assistant_message_id": assistant_msg_id
            }),
        );
        let _ = store.set_kv(&akey, &Value::Object(obs));
    }

    let input_origin = match submission["type"].as_str() {
        Some("user_input") => Some("interactive_user"),
        Some("goal_user_input") => Some("goal_interactive_user"),
        Some("automated_input") => submission["origin"].as_str(),
        _ => None,
    };
    let run_record = json!({
        "input_origin": input_origin,
        "run_id": run_id,
        "conversation_id": conv_id,
        "automation_occurrence_id": automation_occ_id,
        "user_message_id": user_msg_id,
        "user_text": user_text,
        "assistant_message_id": assistant_msg_id,
        "invocation_config_digest": inv_digest,
        "core_config": core_config,
        "host_id": host_id,
        "session_id": session_id,
        "turn_id": turn_id,
        "status": "running",
        "turn_status": "running",
        "sequence": 1u64,
        "checkpoint_revision": "1",
        "checkpoint_event_cursor": "1",
        "permission_projection_revision": 1u64,
        "pending_permissions": [],
        "requests": [initial_request],
        "consumed_request_ids": [],
        "journal_identity": journal_id,
        "journal_seq": 0u64,
        "journal_reasoning_text": "",
        "assistant_text": "",
        "tool_parts": {},
        "created_at_ms": created_at_ms
    });
    store
        .set_kv(&format!("committed_run:{run_id}"), &run_record)
        .map_err(|e| ("storage_error", e.to_string()))?;
    let _ = store.set_kv(
        &format!("run_identity:{run_id}"),
        &json!({
            "run_id": run_id,
            "conversation_id": conv_id,
            "user_message_id": user_msg_id,
            "assistant_message_id": assistant_msg_id,
            "host_id": host_id,
            "invocation_config_digest": inv_digest
        }),
    );
    register_active_run(
        store,
        conv_id,
        json!({
            "conversation_id": conv_id,
            "run_id": run_id,
            "kind": "local",
            "assistant_message_id": assistant_msg_id,
            "next_event_sequence": 1i64,
            "invocation_config_digest": inv_digest,
            "status": "running"
        }),
    );
    Ok(json!({
        "run_id": run_id,
        "conversation_id": conv_id,
        "user_message_id": user_msg_id,
        "assistant_message_id": assistant_msg_id,
        "invocation_config_digest": inv_digest,
        "status": "running",
        "events": [],
        "traces": [],
        "execution": {
            "control": {
                "session_id": session_id,
                "revision": 1u64,
                "active_turn_id": turn_id,
                "turn_status": "running",
                "permission_projection_revision": 1u64,
                "last_event_cursor": {"sequence": 1u64}
            },
            "permissions": {
                "revision": 1u64,
                "pending": []
            }
        }
    }))
}

fn run_is_terminal(run: &Value) -> bool {
    matches!(
        run["status"].as_str(),
        Some("completed" | "finished" | "incomplete" | "failed" | "cancelled")
    )
}

// Waiting for a permission decision does not start the guarded operation. Once the
// user stops, prompts can be retired together, even if a device had displayed one.
fn close_interrupted_permission_wait(
    store: &Store,
    run: &Value,
    conversation: &str,
) -> Result<Option<Value>, (&'static str, String)> {
    if run["status"] != "running" || run["turn_status"] != "cancelled" {
        return Ok(None);
    }
    let consumed = run["consumed_request_ids"].as_array();
    let mut outstanding = run["requests"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| !consumed.is_some_and(|ids| ids.contains(&r["request_id"])));
    let Some(first) = outstanding.next() else {
        return Ok(None);
    };
    if !std::iter::once(first)
        .chain(outstanding)
        .all(|r| r["payload"]["type"] == "request_permission")
    {
        return Ok(None);
    }
    if lookup_active_run(store, conversation).is_none_or(|active| active["run_id"] != run["run_id"])
    {
        return Ok(None);
    }
    reduce_host_response(
        store,
        &json!({
            "conversation_id": conversation, "run_id": run["run_id"],
            "response": {"request_id": first["request_id"], "payload": {"type": "cancelled"}}
        }),
        None,
    )
    .map(Some)
}

fn terminal_assistant_message(run: &Value) -> Value {
    let assistant_msg_id = &run["assistant_message_id"];
    let text = run
        .get("assistant_text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let reasoning = run
        .get("journal_reasoning_text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let completed_tools = run
        .get("completed_tools")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut message = json!({
        "id": assistant_msg_id,
        "message_id": assistant_msg_id,
        "role": "assistant",
        "content": text,
        "reasoning": reasoning,
        "toolCalls": completed_tools,
        "status": run["status"]
    });
    if run["status"] == "failed" {
        let error = &run["error"];
        if let Some(detail) = error["message"].as_str().or_else(|| error.as_str()) {
            message["error"] = json!(nola_llm::PrivacyRedactor::redact_text(detail));
        }
        if let Some(code) = error["code"].as_str() {
            message["error_code"] = json!(code);
        }
    }
    message
}

fn unchanged_run_response(run: &Value) -> Value {
    let sequence = run["sequence"].as_u64().unwrap_or(1);
    json!({
        "events": [], "traces": [],
        "control": {
            "session_id": run["session_id"].as_str().or_else(|| run["conversation_id"].as_str()),
            "revision": sequence,
            "active_turn_id": if run_is_terminal(run) { Value::Null } else { run["turn_id"].clone() },
            "turn_status": run["turn_status"],
            "permission_projection_revision": run["permission_projection_revision"].as_u64().unwrap_or(1),
            "last_event_cursor": {"sequence": sequence}
        }
    })
}

fn committed_owner<'a>(run: &'a Value, input: &Value) -> Result<&'a str, (&'static str, String)> {
    let owner = run["conversation_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or((
            "invalid_state",
            "Committed run has no conversation owner".into(),
        ))?;
    if input["conversation_id"]
        .as_str()
        .is_some_and(|id| !id.is_empty() && id != owner)
    {
        return Err((
            "invalid_argument",
            "Run belongs to a different conversation".into(),
        ));
    }
    Ok(owner)
}

pub(super) fn dispatch_claim_committed_host_requests(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let run_id = input
        .get("run_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    let worker_gen = input
        .get("worker_generation")
        .and_then(|v| v.as_str())
        .unwrap_or("worker");
    let lease_owner = input
        .get("lease_owner")
        .and_then(|v| v.as_str())
        .unwrap_or("owner");
    let claimed_at = input
        .get("claimed_at_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(now_ms);
    let expires_at = input
        .get("lease_expires_at_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(claimed_at + 240_000);
    let limit = input.get("limit").and_then(|v| v.as_u64()).unwrap_or(64) as usize;
    let key = format!("committed_run:{run_id}");
    // Resolve disallowed effects in Core before a device receives an executable request.
    // The user may revoke access after the model saw its catalog or a grant was saved.
    let (mut run, consumed, groups) = loop {
        let run = store
            .get_kv(&key)
            .map_err(|e| ("storage_error", e.to_string()))?
            .ok_or(("not_found", format!("committed run '{run_id}' not found")))?;
        let owner = committed_owner(&run, input)?;
        if run_is_terminal(&run) || close_interrupted_permission_wait(store, &run, owner)?.is_some() {
            return Ok(json!({"run_id": run_id, "requests": []}));
        }
        let groups = conversation_access::blocked(store, owner)?;
        let consumed: HashSet<String> = run["consumed_request_ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        let rejected = run["requests"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|request| {
                let payload = &request["payload"];
                if !request["delivery"].is_null()
                    || consumed.contains(request["request_id"].as_str().unwrap_or(""))
                    || !matches!(
                        payload["type"].as_str(),
                        Some("execute_tool" | "request_permission")
                    )
                {
                    return None;
                }
                let tool = payload["capability_id"]
                    .as_str()
                    .or_else(|| payload["tool_name"].as_str())
                    .unwrap_or("");
                if conversation_access::tool_blocked(&groups, tool) {
                    return Some((
                        request,
                        "conversation_access_denied",
                        "This tool is disabled in this conversation.",
                    ));
                }
                if run
                    .pointer("/core_config/tools")
                    .and_then(Value::as_array)
                    .is_some_and(|tools| {
                        !tools.iter().any(|schema| {
                            schema
                                .pointer("/function/name")
                                .or_else(|| schema.get("name"))
                                .and_then(Value::as_str)
                                == Some(tool)
                        })
                    })
                {
                    return Some((
                        request,
                        "tool_not_available",
                        "This tool is not in the current model catalog.",
                    ));
                }
                None
            });
        let Some((request, code, reason)) = rejected else {
            break (run, consumed, groups);
        };
        let p = &request["payload"];
        let response = if p["type"] == "request_permission" {
            json!({"type": "permission_resolved", "permission_request_id": p["permission_request_id"], "decision": "deny"})
        } else {
            json!({"type": "tool_completed", "call_id": p["call_id"], "is_error": true,
                "output": {"is_error":true, "code":code, "text":reason}})
        };
        reduce_host_response(
            store,
            &json!({"run_id":run_id, "response":{"request_id":request["request_id"], "payload":response}}),
            None,
        )?;
    };
    let interrupted_request = interrupted_model_request(&run);
    if let Some(request) = interrupted_request.filter(|r| model_delivery_never_started(&run, r)) {
        // Claim installs the lease before releasing a delivery to any worker.
        // A request without any lease or started attempt was never sent.
        reduce_host_response(
            store,
            &json!({"run_id": run_id, "response": {
                "request_id": request["request_id"], "payload": {"type": "model_cancelled_before_delivery"}
            }}),
            None,
        )?;
        return Ok(json!({"run_id": run_id, "requests": []}));
    }
    let interrupted_model = interrupted_request.is_some();
    if interrupted_model && run["orphaned_recovered"] == true {
        return Ok(json!({"run_id": run_id, "requests": []}));
    }
    let conversation = run["conversation_id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let cloud = run
        .pointer("/core_config/discloses_to_cloud")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let mut claimed_out = Vec::new();
    if let Some(reqs) = run.get_mut("requests").and_then(|v| v.as_array_mut()) {
        for r in reqs.iter_mut() {
            if claimed_out.len() >= limit {
                break;
            }
            let rid = r.get("request_id").and_then(|v| v.as_str()).unwrap_or("");
            if consumed.contains(rid) {
                continue;
            }
            // Preserve existing active delivery lease for the same worker so repeated claims
            // never rebind an in-flight Host effect without a recovery boundary.
            if let Some(existing_del) = r.get("delivery").and_then(|v| v.as_object()) {
                let existing_exp = existing_del
                    .get("lease_expires_at_ms")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                if existing_exp > claimed_at {
                    let same_worker = existing_del
                        .get("worker_generation")
                        .and_then(|v| v.as_str())
                        == Some(worker_gen)
                        && existing_del.get("lease_owner").and_then(|v| v.as_str())
                            == Some(lease_owner);
                    if same_worker {
                        let mut outbound = r.clone();
                        conversation_access::prepare_delivery(
                            &mut outbound,
                            &groups,
                            store,
                            &conversation,
                            cloud,
                        )?;
                        claimed_out.push(outbound);
                    }
                    continue;
                }
            }
            // Only the live owner can confirm its interrupted producer. A cold reader
            // inspects the old lease and explicitly closes it with its outcome unknown.
            if interrupted_model {
                continue;
            }
            let lease_token = new_id();
            let attempt_id = r
                .get("attempt_id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let delivery = json!({
                "attempt_id": attempt_id,
                "worker_generation": worker_gen,
                "lease_owner": lease_owner,
                "lease_token": lease_token,
                "claimed_at_ms": claimed_at,
                "lease_expires_at_ms": expires_at
            });
            if let Some(obj) = r.as_object_mut() {
                obj.insert("attempt_id".into(), json!(attempt_id));
                obj.insert("lease_id".into(), json!(lease_token));
                obj.insert("delivery".into(), delivery);
            }
            let mut outbound = r.clone();
            conversation_access::prepare_delivery(
                &mut outbound,
                &groups,
                store,
                &conversation,
                cloud,
            )?;
            claimed_out.push(outbound);
        }
    }
    store
        .set_kv(&key, &run)
        .map_err(|e| ("storage_error", e.to_string()))?;
    Ok(json!({
        "run_id": run_id,
        "requests": claimed_out
    }))
}

pub(super) fn dispatch_load_committed_host_requests(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let run_id = args
        .get("run_id")
        .or_else(|| args.get("input").and_then(|i| i.get("run_id")))
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    let run = store
        .get_kv(&format!("committed_run:{run_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?;
    let consumed: HashSet<String> = run
        .as_ref()
        .and_then(|r| r.get("consumed_request_ids"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let reqs: Vec<Value> = run
        .as_ref()
        .and_then(|r| r.get("requests"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|r| {
            let rid = r.get("request_id").and_then(|v| v.as_str()).unwrap_or("");
            !consumed.contains(rid)
        })
        .collect();
    Ok(json!({
        "run_id": run_id,
        "requests": reqs
    }))
}

// A model-only interrupt can be closed explicitly after its producer disappears.
// A pending tool, a second delivery, or an unknown lease requires its own recovery.
fn interrupted_model_request(run: &Value) -> Option<&Value> {
    if run["status"] != "running" || run["turn_status"] != "cancelled" {
        return None;
    }
    let consumed = run["consumed_request_ids"].as_array();
    let mut pending = run["requests"]
        .as_array()?
        .iter()
        .filter(|request| !consumed.is_some_and(|ids| ids.contains(&request["request_id"])));
    let request = pending.next()?;
    (pending.next().is_none()
        && request.pointer("/payload/type")?.as_str()? == "model_stream"
        && request["effect_id"].is_string()
        && request["request_id"].is_string())
    .then_some(request)
}

fn model_delivery_never_started(run: &Value, request: &Value) -> bool {
    request["delivery"].is_null()
        && request["attempt_started"] != true
        && !run["started_attempt_request_ids"]
            .as_array()
            .is_some_and(|ids| ids.contains(&request["request_id"]))
}

/// Preserve a leased mobile model request when its daemon disappears. The provider
/// may have accepted it, so the owner must survive until an explicit resolution.
pub(super) fn retain_unknown_model_on_restart(
    store: &Store, conversation: &str, run_id: &str, now: i64,
) -> Result<bool, nola_store::StoreError> {
    store.with_write_tx(|tx| {
        let key = format!("committed_run:{run_id}");
        let Some(mut run) = tx.get_kv(&key)? else { return Ok(false) };
        if run["conversation_id"] != conversation || run["status"] != "running"
            || tx.get_kv(&format!("current_run:{conversation}"))?
                .is_none_or(|owner| owner["run_id"] != run_id) {
            return Ok(false);
        }
        run["turn_status"] = json!("cancelled");
        if !interrupted_model_request(&run).is_some_and(|r| !model_delivery_never_started(&run, r)) {
            return Ok(false);
        }
        if run["orphaned_recovered"] != true {
            run["orphaned_recovered"] = json!(true);
            run["interrupted_at_ms"] = json!(now);
            tx.set_kv(&key, &run)?;
        }
        Ok(true)
    })
}

pub(super) fn interrupted_model_inspection(
    store: &Store,
    conversation: &str,
    run_id: &str,
) -> Result<Option<Value>, (&'static str, String)> {
    let Some(run) = store
        .get_kv(&format!("committed_run:{run_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?
    else {
        return Ok(None);
    };
    let Some(request) = interrupted_model_request(&run) else {
        return Ok(None);
    };
    if lookup_active_run(store, conversation)
        .as_ref()
        .and_then(|v| v["run_id"].as_str())
        != Some(run_id)
    {
        return Ok(None);
    }
    let mut delivery = request["delivery"].clone();
    if delivery.is_null() && !model_delivery_never_started(&run, request) {
        // Older recovery could already have released a started attempt. This is a
        // decision fence for that absent lease; it can never authorize a dispatch.
        delivery = json!({"attempt_id": request["attempt_id"], "worker_generation": "released",
            "lease_owner": "released", "lease_token": "released"});
    }
    if run["conversation_id"] != conversation
        || !run["invocation_config_digest"].is_string()
        || ![
            "attempt_id",
            "worker_generation",
            "lease_owner",
            "lease_token",
        ]
        .iter()
        .all(|field| delivery[field].is_string())
    {
        return Ok(None);
    }
    Ok(Some(json!({
        "conversation_id": conversation, "run_id": run_id, "assistant_message_id": run["assistant_message_id"],
        "invocation_config_digest": run["invocation_config_digest"], "retry_allowed": false, "independent_pending_effects": 0,
        "targets": [{"request_id": request["request_id"], "effect_id": request["effect_id"],
            "attempt_id": delivery["attempt_id"], "worker_generation": delivery["worker_generation"],
            "lease_owner": delivery["lease_owner"], "lease_token": delivery["lease_token"],
            "expected_attempt_revision": run["sequence"]}]
    })))
}

pub(super) fn preserve_unknown_model_outcome(
    store: &Store,
    decision: &Value,
) -> Result<Value, (&'static str, String)> {
    let conv = decision["conversation_id"].as_str().unwrap_or_default();
    let run_id = decision["run_id"].as_str().unwrap_or_default();
    let Some(plan) = interrupted_model_inspection(store, conv, run_id)? else {
        return Ok(json!({"outcome": "conflict", "code": "recovery_target_changed"}));
    };
    if plan["targets"] != decision["targets"]
        || plan["invocation_config_digest"] != decision["invocation_config_digest"]
        || decision.pointer("/choice/kind").and_then(Value::as_str) != Some("keep_unknown_blocked")
        || decision["resolution_id"].as_str().is_none_or(str::is_empty)
    {
        return Ok(json!({"outcome": "conflict", "code": "recovery_target_changed"}));
    }
    let args = json!({"conversation_id": conv, "run_id": run_id, "response": {
        "request_id": plan["targets"][0]["request_id"], "payload": {"type": "cancelled"}}});
    reduce_host_response(store, &args, Some(&plan["targets"][0]))?;
    Ok(
        json!({"outcome": "unknown_preserved_blocked", "resolution_id": decision["resolution_id"], "run_id": run_id}),
    )
}

pub(super) fn dispatch_reduce_and_accept_host_response(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    reduce_host_response(store, args, None)
}

fn reduce_host_response(
    store: &Store,
    args: &Value,
    unknown: Option<&Value>,
) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let run_id = input
        .get("run_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    let response = input
        .get("response")
        .ok_or(("invalid_argument", "missing 'response'".into()))?;
    let key = format!("committed_run:{run_id}");
    let mut run = store
        .get_kv(&key)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or(("not_found", format!("committed run '{run_id}' not found")))?;
    let eff_conv = committed_owner(&run, input)?.to_owned();
    let req_id_str = response
        .get("request_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let seq = run.get("sequence").and_then(|v| v.as_u64()).unwrap_or(0) + 1;
    let payload = response.get("payload").cloned().unwrap_or(Value::Null);
    let ev_type = payload.get("type").and_then(|v| v.as_str()).unwrap_or("");
    let session_id = run
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or(&eff_conv)
        .to_string();
    let turn_id = run
        .get("turn_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let assistant_msg_id = run
        .get("assistant_message_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let host_id = run
        .get("host_id")
        .and_then(|v| v.as_str())
        .unwrap_or("local-host")
        .to_string();

    let duplicate_completion = matches!(
        ev_type,
        "model_completed" | "tool_completed" | "permission_resolved"
    ) && !req_id_str.is_empty()
        && run["consumed_request_ids"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == &req_id_str));
    if run_is_terminal(&run) || duplicate_completion {
        return Ok(unchanged_run_response(&run));
    }

    // A joined model producer can confirm its own interrupt on the original lease.
    // Never let that receipt retire a concurrent tool or a replacement delivery.
    let unissued_stop = ev_type == "model_cancelled_before_delivery"
        && interrupted_model_request(&run).is_some_and(|request| {
            model_delivery_never_started(&run, request)
                && request["request_id"] == response["request_id"]
                && run["conversation_id"] == eff_conv
        })
        && lookup_active_run(store, &eff_conv)
            .as_ref()
            .and_then(|v| v["run_id"].as_str())
            == Some(run_id);
    if unknown.is_none()
        && interrupted_model_request(&run).is_some()
        && ev_type != "cancellation_confirmed"
        && !unissued_stop
    {
        return Err((
            "conflict",
            "Model delivery was interrupted; await its stop or resolve its outcome".into(),
        ));
    }
    if let Some(target) = unknown {
        let request = interrupted_model_request(&run);
        if request.is_none_or(|request| {
            request["request_id"] != target["request_id"]
                || request["effect_id"] != target["effect_id"]
                || !(request["delivery"]["lease_token"] == target["lease_token"]
                    || (request["delivery"].is_null()
                        && target["lease_token"] == "released"
                        && request["attempt_id"] == target["attempt_id"]))
        }) || run["sequence"] != target["expected_attempt_revision"]
        {
            return Err(("conflict", "Model recovery target changed".into()));
        }
        run["blocked_model_effect"] = target["effect_id"].clone();
    }
    let model_confirmation = ev_type == "cancellation_confirmed"
        && run["requests"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|r| r["request_id"] == response["request_id"])
            .is_none_or(|r| {
                r.pointer("/payload/type").and_then(Value::as_str) == Some("model_stream")
                    || r["effect_id"] != response["effect_id"]
            });
    let ev_type = if model_confirmation {
        let request = interrupted_model_request(&run);
        if run["conversation_id"] != eff_conv
            || lookup_active_run(store, &eff_conv)
                .as_ref()
                .and_then(|v| v["run_id"].as_str())
                != Some(run_id)
            || request.is_none_or(|request| {
                request["request_id"] != response["request_id"]
                    || request["effect_id"] != payload["target_effect_id"]
                    || request["effect_id"] != response["effect_id"]
                    || request["session_id"] != response["session_id"]
                    || request["turn_id"] != response["turn_id"]
                    || !["lease_token", "worker_generation", "lease_owner"]
                        .iter()
                        .all(|field| {
                            request["delivery"][field].is_string()
                                && request["delivery"][field] == response["delivery"][field]
                        })
            })
        {
            return Err((
                "invalid_argument",
                "Cancellation does not match the outstanding model delivery".into(),
            ));
        }
        "cancelled"
    } else if unissued_stop {
        "cancelled"
    } else {
        ev_type
    };
    run["sequence"] = json!(seq);
    let mut is_terminal = false;
    let mut run_persisted = false;
    let mut durable_grant = None;
    let mut publications: Vec<Value> = Vec::new();
    match ev_type {
        "model_attempt_started" => {
            if !req_id_str.is_empty() {
                if let Some(obj) = run.as_object_mut() {
                    let arr = obj
                        .entry("started_attempt_request_ids".to_string())
                        .or_insert_with(|| json!([]));
                    if let Some(list) = arr.as_array_mut() {
                        if !list.iter().any(|v| v.as_str() == Some(req_id_str.as_str())) {
                            list.push(json!(req_id_str));
                        }
                    }
                }
            }
        }
        "completed" | "finished" | "incomplete" | "failed" | "cancelled" => {
            is_terminal = true;
            run["status"] = json!(ev_type);
            run["turn_status"] = json!(ev_type);
            if let Some(err) = payload.get("error") {
                run["error"] = err.clone();
            }
            if !req_id_str.is_empty() {
                if let Some(arr) = run
                    .get_mut("consumed_request_ids")
                    .and_then(|v| v.as_array_mut())
                {
                    arr.push(json!(req_id_str));
                }
            }
            if run
                .get("journal_reasoning_sealed")
                .and_then(|v| v.as_bool())
                != Some(true)
            {
                if let Some(r_pid) = run
                    .get("journal_reasoning_part_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                {
                    let r_text = run
                        .get("journal_reasoning_text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let r_state = match ev_type {
                        "failed" => "failed",
                        "cancelled" => "cancelled",
                        _ => "completed",
                    };
                    let cursor = publish_journal_part(
                        store,
                        &mut run,
                        &r_pid,
                        0,
                        "reasoning",
                        json!({
                            "state": r_state,
                            "title": {"kind": "inline", "value": "Thinking"}
                        }),
                        &[("reasoning_summary", r_text)],
                    );
                    run["journal_reasoning_sealed"] = json!(true);
                    publications.push(cursor);
                }
            }
        }
        "text_delta" | "output_text_delta" | "model_committed_delta" | "model_delta" => {
            let channel = payload
                .get("channel")
                .and_then(|v| v.as_str())
                .unwrap_or("text");
            if let Some(delta) = payload
                .get("delta")
                .or_else(|| payload.get("text"))
                .and_then(|v| v.as_str())
            {
                // Resolve journal_identity once outside the write tx, then atomically commit
                // all journal part writes + committed_run state in a SINGLE SQLite transaction
                // (1 F_FULLFSYNC instead of 8-15 per streaming delta).
                let identity = run.get("journal_identity").cloned().unwrap_or_else(|| {
                    let id = journal_identity_value(store, &eff_conv, run_id, &assistant_msg_id);
                    run["journal_identity"] = id.clone();
                    id
                });
                store
                    .with_write_tx(|tx| {
                        if channel == "reasoning" {
                            let mut r_acc = run
                                .get("journal_reasoning_text")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            r_acc.push_str(delta);
                            run["journal_reasoning_text"] = json!(r_acc);
                            let r_part_id = payload
                                .get("part_id")
                                .and_then(|v| v.as_str())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("{assistant_msg_id}:reasoning"));
                            run["journal_reasoning_part_id"] = json!(r_part_id);
                            run["journal_reasoning_sealed"] = json!(false);
                            let cursor = publish_journal_part_in_tx(
                                tx,
                                identity,
                                &mut run,
                                &r_part_id,
                                0,
                                "reasoning",
                                json!({
                                    "state": "running",
                                    "title": {"kind": "inline", "value": "Thinking"}
                                }),
                                &[("reasoning_summary", r_acc)],
                            );
                            publications.push(cursor);
                        } else {
                            // Seal any active reasoning part as soon as body text starts streaming so
                            // clients stop showing a "Thinking" spinner while the answer is being written.
                            if run
                                .get("journal_reasoning_sealed")
                                .and_then(|v| v.as_bool())
                                != Some(true)
                            {
                                if let Some(r_pid) = run
                                    .get("journal_reasoning_part_id")
                                    .and_then(|v| v.as_str())
                                    .map(ToString::to_string)
                                {
                                    let r_text = run
                                        .get("journal_reasoning_text")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                    let r_cursor = publish_journal_part_in_tx(
                                        tx,
                                        identity.clone(),
                                        &mut run,
                                        &r_pid,
                                        0,
                                        "reasoning",
                                        json!({
                                            "state": "completed",
                                            "title": {"kind": "inline", "value": "Thinking"}
                                        }),
                                        &[("reasoning_summary", r_text)],
                                    );
                                    run["journal_reasoning_sealed"] = json!(true);
                                    publications.push(r_cursor);
                                }
                            }
                            let mut acc = run
                                .get("assistant_text")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            acc.push_str(delta);
                            run["assistant_text"] = json!(acc);
                            let t_part_id = payload
                                .get("part_id")
                                .and_then(|v| v.as_str())
                                .map(ToString::to_string)
                                .unwrap_or_else(|| format!("{assistant_msg_id}:text"));
                            run["journal_text_part_id"] = json!(t_part_id);
                            let cursor = publish_journal_part_in_tx(
                                tx,
                                identity,
                                &mut run,
                                &t_part_id,
                                2,
                                "text",
                                json!({
                                    "visibility": "public",
                                    "is_final": false
                                }),
                                &[("markdown", acc)],
                            );
                            publications.push(cursor);
                        }
                        tx.set_kv(&key, &run)?;
                        Ok(())
                    })
                    .map_err(|e| ("storage_error", e.to_string()))?;
                run_persisted = true;
            }
        }
        "tool_progress" => {
            let active_tool_id = run
                .get("active_tool_call_id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string);
            if let Some(cid) = active_tool_id {
                let title = payload
                    .get("title")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Running tool")
                    .to_string();
                let summary = payload
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                let tool_meta = run
                    .pointer(&format!("/tool_parts/{cid}"))
                    .cloned()
                    .unwrap_or_else(|| json!({"name": "tool", "arguments": {}}));
                let name = tool_meta
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("tool");
                let arguments = tool_meta
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let mut data = json!({
                    "tool_call_id": cid,
                    "capability_id": name,
                    "state": "running",
                    "execution_source": {"kind": "model"},
                    "title": {"kind": "inline", "value": title},
                    "origin": {"kind": "builtin"},
                    "artifacts": "tool_artifacts",
                    "affected_resources": {"kind": "inline", "value": []}
                });
                if let Some(s) = summary {
                    data["summary"] = json!({"kind": "inline", "value": s});
                }
                let input_body = json!({"protocol_version": 1, "value": arguments}).to_string();
                let artifacts_body = json!({"protocol_version": 1, "artifacts": []}).to_string();
                let cursor = publish_journal_part(
                    store,
                    &mut run,
                    &format!("tool:{cid}"),
                    1,
                    "tool",
                    data,
                    &[
                        ("tool_input", input_body),
                        ("tool_artifacts", artifacts_body),
                    ],
                );
                publications.push(cursor);
            }
        }
        "permission_resolved" => {
            durable_grant = resolve_tool_permission(store, &mut run, &payload)?;
        }
        "model_completed" => {
            if !req_id_str.is_empty() {
                if let Some(arr) = run
                    .get_mut("consumed_request_ids")
                    .and_then(|v| v.as_array_mut())
                {
                    arr.push(json!(req_id_str));
                }
            }
            // Extract any text from non-reasoning assistant message items
            if let Some(items) = payload.get("items").and_then(|v| v.as_array()) {
                let mut text_parts = Vec::new();
                for item in items {
                    if item.get("type").and_then(|v| v.as_str()) == Some("reasoning") {
                        continue;
                    }
                    if let Some(t) = item
                        .get("text")
                        .or_else(|| item.get("content"))
                        .and_then(|v| v.as_str())
                    {
                        if !t.is_empty() {
                            text_parts.push(t.to_string());
                        }
                    }
                }
                if !text_parts.is_empty() {
                    run["assistant_text"] = json!(text_parts.join("\n"));
                }
            }
            let tool_calls = payload
                .get("tool_calls")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            if tool_calls.is_empty() {
                is_terminal = true;
                run["status"] = json!("completed");
                run["turn_status"] = json!("completed");
                let mut final_reasoning = String::new();
                if let Some(r_pid) = run
                    .get("journal_reasoning_part_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                {
                    let r_text = run
                        .get("journal_reasoning_text")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    final_reasoning = r_text.clone();
                    if run
                        .get("journal_reasoning_sealed")
                        .and_then(|v| v.as_bool())
                        != Some(true)
                    {
                        let _ = publish_journal_part(
                            store,
                            &mut run,
                            &r_pid,
                            0,
                            "reasoning",
                            json!({
                                "state": "completed",
                                "title": {"kind": "inline", "value": "Thinking"}
                            }),
                            &[("reasoning_summary", r_text)],
                        );
                        run["journal_reasoning_sealed"] = json!(true);
                    }
                }
                let final_text = run
                    .get("assistant_text")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let t_part_id = run
                    .get("journal_text_part_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("{assistant_msg_id}:text"));
                let cursor = publish_journal_part(
                    store,
                    &mut run,
                    &t_part_id,
                    2,
                    "text",
                    json!({
                        "visibility": "public",
                        "is_final": true
                    }),
                    &[("markdown", final_text.clone())],
                );
                if !final_reasoning.is_empty() {
                    run["journal_reasoning_text"] = json!(final_reasoning);
                }
                publications.push(cursor);
            } else {
                run["round_tool_offset"] =
                    json!(run["completed_tools"].as_array().map_or(0, Vec::len));
                run["round_assistant_items"] = payload["items"].clone();
                // Seal preceding reasoning round before tool calls begin.
                if run
                    .get("journal_reasoning_sealed")
                    .and_then(|v| v.as_bool())
                    != Some(true)
                {
                    if let Some(r_pid) = run
                        .get("journal_reasoning_part_id")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                    {
                        let r_text = run
                            .get("journal_reasoning_text")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string();
                        let r_cursor = publish_journal_part(
                            store,
                            &mut run,
                            &r_pid,
                            0,
                            "reasoning",
                            json!({
                                "state": "completed",
                                "title": {"kind": "inline", "value": "Thinking"}
                            }),
                            &[("reasoning_summary", r_text)],
                        );
                        run["journal_reasoning_sealed"] = json!(true);
                        publications.push(r_cursor);
                    }
                }
                // Enqueue either request_permission or execute_tool for each tool call.
                let caps = run
                    .pointer("/core_config/host_catalog/capabilities")
                    .and_then(|v| v.as_object())
                    .cloned()
                    .unwrap_or_default();
                let rules = run
                    .pointer("/core_config/permission_rules/rules")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let is_allow_all = run
                    .pointer("/core_config/permission_profile")
                    .or_else(|| run.pointer("/core_config/permissionProfile"))
                    .and_then(|v| v.as_str())
                    .is_some_and(|p| p.trim().eq_ignore_ascii_case("allow_all"));
                let saved_grants = store
                    .get_kv(&format!("conv_tool_grants:{eff_conv}"))
                    .ok()
                    .flatten()
                    .and_then(|v| v.as_object().cloned())
                    .unwrap_or_default();
                for tc in tool_calls {
                    let call_id = tc
                        .get("call_id")
                        .or_else(|| tc.get("id"))
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                        .unwrap_or_else(new_id);
                    let name = tc
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let arguments = tc.get("arguments").cloned().unwrap_or_else(|| json!({}));
                    let cap = caps.get(&name);
                    let perm_domain = cap
                        .and_then(|c| c.pointer("/input_normalization/permission_contract/domain"))
                        .or_else(|| cap.and_then(|c| c.get("permission_domain")))
                        .and_then(|v| v.as_str());
                    let rule_matches_cap = |r: &Value| {
                        r.get("capability_pattern")
                            .or_else(|| r.get("capability_id"))
                            .or_else(|| r.get("tool"))
                            .or_else(|| r.get("tool_name"))
                            .or_else(|| r.get("matcher"))
                            .and_then(|v| v.as_str())
                            .is_some_and(|m| {
                                m == name || m == "*" || perm_domain.is_some_and(|d| m == d)
                            })
                    };
                    let rule_denies = rules.iter().any(|r| {
                        let decision_deny = r
                            .get("decision")
                            .or_else(|| r.get("action"))
                            .and_then(|v| v.as_str())
                            .is_some_and(|d| d.trim().eq_ignore_ascii_case("deny"));
                        decision_deny && rule_matches_cap(r)
                    });
                    if rule_denies {
                        record_device_tool_denial(&mut run, &call_id, &name, &arguments)?;
                        continue;
                    }
                    let rule_asks = rules.iter().any(|r| {
                        let decision_ask = r
                            .get("decision")
                            .or_else(|| r.get("action"))
                            .and_then(|v| v.as_str())
                            .is_some_and(|d| d.trim().eq_ignore_ascii_case("ask"));
                        decision_ask && rule_matches_cap(r)
                    });
                    let resource = arguments
                        .get("path")
                        .or_else(|| arguments.get("url"))
                        .or_else(|| arguments.get("uri"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let grant_key = format!("{name}:{resource}");
                    let saved_grant = saved_grants.get(&grant_key).cloned();
                    if ((!is_allow_all && perm_domain.is_some()) || rule_asks)
                        && saved_grant.is_none()
                    {
                        let perm_req_id = new_id();
                        let host_req_id = new_id();
                        let perm_effect_id = new_id();
                        let _ = store
                            .set_kv(&format!("perm_request_run:{perm_req_id}"), &json!(run_id));
                        let _ =
                            store.set_kv(&format!("effect_run:{perm_effect_id}"), &json!(run_id));
                        let next_perm_rev = run
                            .get("permission_projection_revision")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(1)
                            + 1;
                        run["permission_projection_revision"] = json!(next_perm_rev);
                        run["turn_status"] = json!("awaiting_permission");
                        let rationale = format!("Permission required for {name}");
                        let perm_domain_str = perm_domain.unwrap_or(&name);
                        let approval_meta = nola_engine::classify_approval_metadata(
                            &name,
                            &arguments,
                            &rationale,
                        );
                        let pending_entry = json!({
                            "allow_conversation": approval_meta.allow_session_grant,
                            "allow_session_grant": approval_meta.allow_session_grant,
                            "risk_level": approval_meta.risk_level,
                            "suggested_prefix": approval_meta.suggested_prefix,
                            "request_id": perm_req_id,
                            "permission_request_id": perm_req_id,
                            "host_request_id": host_req_id,
                            "capability_id": name,
                            "resource": resource,
                            "call_id": call_id,
                            "turn_id": turn_id,
                            "arguments": arguments,
                            "permission_domain": perm_domain_str,
                            "rationale": rationale,
                            "evaluation": {
                                "decision": "ask",
                                "capability": perm_domain_str,
                                "resource": resource
                            },
                            "permission_instructions": []
                        });
                        if let Some(p_arr) = run
                            .get_mut("pending_permissions")
                            .and_then(|v| v.as_array_mut())
                        {
                            p_arr.push(pending_entry);
                        }
                        let host_req = json!({
                            "request_id": host_req_id,
                            "attempt_id": new_id(),
                            "delegated_invocation_id": Value::Null,
                            "effect_id": perm_effect_id,
                            "host_id": host_id,
                            "lease_id": Value::Null,
                            "session_id": session_id,
                            "turn_id": turn_id,
                            "catalog_revision": 1,
                            "availability_epoch": 1,
                            "delivery": Value::Null,
                            "payload": {
                                "type": "request_permission",
                                "permission_request_id": perm_req_id,
                                "capability_id": name,
                                "resource": resource,
                                "reason": format!("Permission required for {name}"),
                                "allow_conversation": approval_meta.allow_session_grant,
                                "allow_session_grant": approval_meta.allow_session_grant,
                                "risk_level": approval_meta.risk_level,
                                "suggested_prefix": approval_meta.suggested_prefix,
                                "permission_instructions": [],
                                "call_id": call_id,
                                "arguments": arguments
                            }
                        });
                        if let Some(reqs) = run.get_mut("requests").and_then(|v| v.as_array_mut()) {
                            reqs.push(host_req);
                        }
                    } else {
                        run["active_tool_call_id"] = json!(call_id);
                        if let Some(tp) = run.get_mut("tool_parts").and_then(|v| v.as_object_mut())
                        {
                            tp.insert(
                                call_id.clone(),
                                json!({"name": name, "arguments": arguments}),
                            );
                        }
                        let input_body =
                            json!({"protocol_version": 1, "value": arguments}).to_string();
                        let artifacts_body =
                            json!({"protocol_version": 1, "artifacts": []}).to_string();
                        let cursor = publish_journal_part(
                            store,
                            &mut run,
                            &format!("tool:{call_id}"),
                            1,
                            "tool",
                            json!({
                                "tool_call_id": call_id,
                                "capability_id": name,
                                "state": "running",
                                "execution_source": {"kind": "model"},
                                "title": {"kind": "inline", "value": name},
                                "origin": {"kind": "builtin"},
                                "artifacts": "tool_artifacts",
                                "affected_resources": {"kind": "inline", "value": []}
                            }),
                            &[
                                ("tool_input", input_body),
                                ("tool_artifacts", artifacts_body),
                            ],
                        );
                        publications.push(cursor);
                        let arguments_obj = if arguments.is_object() {
                            arguments.clone()
                        } else {
                            json!({})
                        };
                        let perm_profile = run
                            .pointer("/core_config/permission_profile")
                            .and_then(|v| v.as_str())
                            .filter(|s| matches!(*s, "workspace_auto" | "cautious" | "allow_all"))
                            .unwrap_or("workspace_auto")
                            .to_string();
                        let host_req = json!({
                            "request_id": new_id(),
                            "attempt_id": new_id(),
                            "delegated_invocation_id": Value::Null,
                            "effect_id": new_id(),
                            "host_id": host_id,
                            "lease_id": Value::Null,
                            "session_id": session_id,
                            "turn_id": turn_id,
                            "catalog_revision": 1,
                            "availability_epoch": 1,
                            "delivery": Value::Null,
                            "payload": {
                                "type": "execute_tool",
                                "call_id": call_id,
                                "capability_id": name,
                                "tool_name": name,
                                "permission_profile": perm_profile,
                                "input": arguments_obj,
                                "arguments": arguments,
                                "grant": saved_grant.unwrap_or(Value::Null)
                            }
                        });
                        if let Some(reqs) = run.get_mut("requests").and_then(|v| v.as_array_mut()) {
                            reqs.push(host_req);
                        }
                    }
                }
            }
        }
        "tool_completed" => {
            if !req_id_str.is_empty() {
                if let Some(arr) = run
                    .get_mut("consumed_request_ids")
                    .and_then(|v| v.as_array_mut())
                {
                    arr.push(json!(req_id_str));
                }
            }
            let request = run["requests"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|r| r["request_id"] == req_id_str && r["payload"]["type"] == "execute_tool")
                .ok_or((
                    "invalid_argument",
                    "Tool result has no matching execution request".into(),
                ))?;
            let tool = &request["payload"];
            let call_id = tool["call_id"]
                .as_str()
                .ok_or(("invalid_argument", "Missing tool call identity".into()))?
                .to_owned();
            if payload.get("call_id").is_some_and(|v| v != &call_id) {
                return Err((
                    "invalid_argument",
                    "Tool result does not match its execution request".into(),
                ));
            }
            let name = tool["tool_name"]
                .as_str()
                .or_else(|| tool["capability_id"].as_str())
                .unwrap_or("tool")
                .to_owned();
            let arguments = tool["arguments"].clone();
            let is_error = payload["outcome"]
                .as_str()
                .is_some_and(|s| !matches!(s, "succeeded" | "completed" | "success"))
                || payload["is_error"] == true;
            let output_val = payload.get("output").cloned().unwrap_or_else(|| json!({}));
            let preview_text = output_val
                .get("text")
                .or_else(|| output_val.get("content"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let artifacts = payload
                .get("artifacts")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let affected: Vec<Value> = output_val
                .get("resources")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|r| {
                            let uri = r.get("uri").and_then(|v| v.as_str())?;
                            let op = r
                                .get("operation")
                                .and_then(|v| v.as_str())
                                .unwrap_or("read");
                            let rtype = r
                                .get("resource_type")
                                .and_then(|v| v.as_str())
                                .unwrap_or("file");
                            Some(json!({"resource_type": rtype, "uri": uri, "operation": op}))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let input_body = json!({"protocol_version": 1, "value": arguments}).to_string();
            let output_body = json!({"protocol_version": 1, "value": output_val}).to_string();
            let artifacts_body = json!({"protocol_version": 1, "artifacts": artifacts}).to_string();
            let cursor = publish_journal_part(
                store,
                &mut run,
                &format!("tool:{call_id}"),
                1,
                "tool",
                json!({
                    "tool_call_id": call_id,
                    "capability_id": name,
                    "state": if is_error {"failed"} else {"completed"},
                    "execution_source": {"kind": "model"},
                    "title": {"kind": "inline", "value": name},
                    "origin": {"kind": "builtin"},
                    "artifacts": "tool_artifacts",
                    "affected_resources": {"kind": "inline", "value": affected}
                }),
                &[
                    ("tool_input", input_body),
                    ("tool_output", output_body),
                    ("tool_output_text", preview_text.clone()),
                    ("tool_artifacts", artifacts_body),
                ],
            );
            publications.push(cursor);
            finish_device_tool(
                &mut run,
                json!({
                    "id": call_id, "call_id": call_id, "name": name, "arguments": arguments,
                    "is_error": is_error, "summary": preview_text, "output": output_val
                }),
            )?;
        }
        _ => {}
    }
    if is_terminal && !eff_conv.is_empty() {
        let message = terminal_assistant_message(&run);
        store
            .append_event(&eff_conv, "assistant_message", message, 50_000)
            .map_err(|e| ("storage_error", e.to_string()))?;
        clear_active_run(store, &eff_conv);
        let t_part_id = run
            .get("journal_text_part_id")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{assistant_msg_id}:text"));
        let seal = build_and_store_terminal_seal(store, &run, &t_part_id);
        let _ = store.set_kv(
            &format!("run_terminal:{run_id}"),
            &json!({
                "conversation_id": eff_conv,
                "run_id": run_id,
                "assistant_message_id": assistant_msg_id,
                "status": "sealed",
                "result": seal["result"],
                "result_digest": seal["result_digest"],
                "completed_at_ms": seal["completed_at_ms"]
            }),
        );
    }
    if !run_persisted {
        persist_run_response(store, &key, &run, durable_grant)?;
    }
    let perm_rev = run
        .get("permission_projection_revision")
        .and_then(|v| v.as_u64())
        .unwrap_or(1);
    let turn_status = run
        .get("turn_status")
        .and_then(|v| v.as_str())
        .unwrap_or(if is_terminal { "completed" } else { "running" });
    Ok(json!({
        "events": [],
        "traces": [],
        "assistant_publications": publications,
        "control": {
            "session_id": session_id,
            "revision": seq,
            "active_turn_id": if is_terminal { Value::Null } else { json!(turn_id) },
            "turn_status": turn_status,
            "permission_projection_revision": perm_rev,
            "last_event_cursor": {"sequence": seq}
        },
        "ok": true,
        "accepted": true,
        "run_id": run_id,
        "conversation_id": eff_conv,
        "sequence": seq,
        "terminal": is_terminal,
        "status": run["status"]
    }))
}

pub(super) fn dispatch_reduce_and_commit_active_submission(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let run_id = input
        .get("run_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    let submission = input
        .get("submission")
        .ok_or(("invalid_argument", "missing 'submission'".into()))?;
    let key = format!("committed_run:{run_id}");
    let mut run = store
        .get_kv(&key)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or(("not_found", format!("committed run '{run_id}' not found")))?;
    let conv_id = committed_owner(&run, input)?.to_owned();
    if run_is_terminal(&run) {
        return Ok(unchanged_run_response(&run));
    }
    if let Some(expected) = input.get("expected_current_run_id") {
        let owner = super::foreground_run(store, &conv_id)?;
        if expected.as_str() != Some(run_id)
            || owner.as_ref().and_then(|row| row["run_id"].as_str()) != Some(run_id)
            || input["invocation_config_digest"] != run["invocation_config_digest"]
        {
            return Err(("conflict", "Foreground run changed".into()));
        }
    }
    let session_id = run
        .get("session_id")
        .and_then(|v| v.as_str())
        .unwrap_or(&conv_id)
        .to_string();
    let turn_id = run
        .get("turn_id")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let sub_type = submission
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let next_seq = run.get("sequence").and_then(|v| v.as_u64()).unwrap_or(1) + 1;
    run["sequence"] = json!(next_seq);

    let mut durable_grant = None;
    if sub_type == "interrupt" || sub_type == "cancel" {
        let cancellation_id = submission
            .get("cancellation_id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let reason = submission
            .get("reason")
            .and_then(|v| v.as_str())
            .unwrap_or("interrupted")
            .to_string();
        run["turn_status"] = json!("cancelled");
        run["interrupted"] = json!(true);
        run["cancellation_id"] = json!(cancellation_id);
        run["cancellation_reason"] = json!(reason);
        run["interrupted_at_ms"] = json!(input
            .get("committed_at_ms")
            .and_then(|v| v.as_i64())
            .unwrap_or_else(now_ms));
        if let Some(p_arr) = run
            .get_mut("pending_permissions")
            .and_then(|v| v.as_array_mut())
        {
            p_arr.clear();
        }
        if !conv_id.is_empty() {
            let _ = store.set_kv(
                &format!("cancel_requested:{conv_id}"),
                &json!({
                    "run_id": run_id,
                    "cancellation_id": run["cancellation_id"],
                    "reason": run["cancellation_reason"],
                    "requested_at_ms": run["interrupted_at_ms"]
                }),
            );
        }
    } else if sub_type == "permission_response" {
        durable_grant = resolve_tool_permission(store, &mut run, submission)?;
    }
    persist_run_response(store, &key, &run, durable_grant)?;
    if let Some(response) = close_interrupted_permission_wait(store, &run, &conv_id)? {
        return Ok(response);
    }
    if sub_type == "interrupt" || sub_type == "cancel" {
        run["status"] = json!("cancelled");
        let message = terminal_assistant_message(&run);
        store.with_write_tx(|tx| {
            if !conv_id.is_empty() && message["id"].is_string() {
                tx.append_event(&conv_id, "assistant_message", message, 50_000)?;
            }
            tx.set_kv(&key, &run)
        }).map_err(|e| ("storage_error", e.to_string()))?;
        if !conv_id.is_empty()
            && lookup_active_run(store, &conv_id)
                .is_some_and(|active| active["run_id"].as_str() == Some(run_id))
        {
            clear_active_run(store, &conv_id);
        }
    }
    let perm_rev = run
        .get("permission_projection_revision")
        .and_then(|v| v.as_u64())
        .unwrap_or(1);
    Ok(json!({
        "events": [],
        "traces": [],
        "control": {
            "session_id": session_id,
            "active_turn_id": if run_is_terminal(&run) { Value::Null } else { json!(turn_id) },
            "turn_status": run.get("turn_status").and_then(|v| v.as_str()).unwrap_or("running"),
            "permission_projection_revision": perm_rev,
            "last_event_cursor": {"sequence": next_seq}
        }
    }))
}

pub(super) fn dispatch_local_run_message_admission_head(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let conv_id = args
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
    let run_id = args
        .get("run_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    if let Ok(Some(head)) = store.get_kv(&format!("run_admission_head:{conv_id}:{run_id}")) {
        return Ok(head);
    }
    let identity = journal_identity_value(store, conv_id, run_id, &format!("{run_id}:assistant"));
    Ok(json!({
        "identity": identity,
        "sequence": "0",
        "record_digest": "0".repeat(64)
    }))
}

type JournalResult<T> = Result<T, (&'static str, String)>;

fn cursor_error() -> (&'static str, String) {
    (
        "invalid_argument",
        "journal owner, cursor or page mismatch".into(),
    )
}

fn sequence(value: &Value) -> Option<u64> {
    let seq = value.get("sequence")?;
    seq.as_u64().or_else(|| {
        let text = seq.as_str()?;
        let number = text.parse::<u64>().ok()?;
        (number.to_string() == text).then_some(number)
    })
}

fn cursor_of(header: &Value) -> Value {
    json!({"identity":header["identity"],"sequence":header["sequence"],"record_digest":header["record_digest"]})
}

fn zero_cursor(identity: &Value) -> Value {
    json!({"identity":identity,"sequence":"0","record_digest":"0".repeat(64)})
}

fn record_head(record: &Value, admissions: bool) -> &Value {
    if admissions {
        record
    } else {
        &record["header"]
    }
}

fn read_record_page(
    args: &Value,
    mut records: Vec<Value>,
    admissions: bool,
) -> JournalResult<Value> {
    let after = &args["after"];
    let through = &args["through"];
    let identity = &through["identity"];
    let start = sequence(after).ok_or_else(cursor_error)?;
    let end = sequence(through).ok_or_else(cursor_error)?;
    if after["identity"] != *identity || start > end || !identity.is_object() {
        return Err(cursor_error());
    }
    records.retain(|r| record_head(r, admissions)["identity"] == *identity);
    records.sort_by_key(|r| sequence(record_head(r, admissions)));
    let limit = if admissions { 64 } else { 32 };
    let count = args["max_records"]
        .as_u64()
        .unwrap_or(limit)
        .clamp(1, limit) as usize;
    let budget = args["max_encoded_bytes"]
        .as_u64()
        .unwrap_or(262144)
        .min(262144) as usize;
    let mut bytes = 2;
    let mut page = Vec::new();
    let mut next = after.clone();
    if end > 0 {
        match records
            .iter()
            .map(|r| record_head(r, admissions))
            .find(|h| sequence(h) == Some(end))
        {
            Some(retained) if cursor_of(retained) != *through => return Err(cursor_error()),
            None if admissions => return Err(cursor_error()),
            None => return Ok(json!({"status":"snapshot_required"})),
            _ => {}
        }
    }
    for record in records {
        let h = record_head(&record, admissions);
        let seq = sequence(h).ok_or_else(cursor_error)?;
        if seq == start && start > 0 && cursor_of(h) != *after {
            return Err(cursor_error());
        }
        if seq <= start || seq > end {
            continue;
        }
        if admissions && seq != start + page.len() as u64 + 1 {
            return Err(cursor_error());
        }
        let size = serde_json::to_vec(&record)
            .map_err(|_| cursor_error())?
            .len()
            + usize::from(!page.is_empty());
        if page.len() == count || bytes + size > budget {
            break;
        }
        bytes += size;
        next = cursor_of(h);
        page.push(record);
    }
    if page.is_empty() && start != end {
        return Err((
            "page_too_small",
            "record does not fit requested journal page".into(),
        ));
    }
    let mut response = json!({"after":after,"through":through,"next":next,"complete":next == *through,"records":page});
    if !admissions {
        response["status"] = json!("records");
    }
    Ok(response)
}

pub(super) fn dispatch_read_run_message_admissions(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let identity = &args["through"]["identity"];
    let conv = identity["conversation_id"]
        .as_str()
        .ok_or_else(cursor_error)?;
    let run = identity["run_id"].as_str().ok_or_else(cursor_error)?;
    let records = store
        .get_kv(&format!("run_admissions:{conv}:{run}"))
        .map_err(|e| ("storage_error", e.to_string()))?
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    read_record_page(args, records, true)
}

pub(super) fn dispatch_run_message_admission_reception_state(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let through = &args["through"];
    let identity = &through["identity"];
    let (host, conv, run, _) = remote_owner(args, identity)?;
    let end = sequence(through).ok_or_else(cursor_error)?;
    let current = store
        .get_kv(&format!("received_admission:{host}:{conv}:{run}"))
        .map_err(|e| ("storage_error", e.to_string()))?
        .unwrap_or_else(|| zero_cursor(identity));
    if current["identity"] != *identity || (sequence(&current) == Some(end) && current != *through)
    {
        return Err(cursor_error());
    }
    Ok(current)
}

pub(super) fn dispatch_receive_run_message_admissions(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let page = &args["page"];
    let next = &page["next"];
    let identity = &next["identity"];
    let (host, conv, run, _) = remote_owner(args, identity)?;
    let after = &page["after"];
    let through = &page["through"];
    let start = sequence(after).ok_or_else(cursor_error)?;
    let end = sequence(next).ok_or_else(cursor_error)?;
    let limit = sequence(through).ok_or_else(cursor_error)?;
    let records = page["records"].as_array().ok_or_else(cursor_error)?;
    if after["identity"] != *identity
        || through["identity"] != *identity
        || end > limit
        || end.checked_sub(start) != Some(records.len() as u64)
        || records.len() > 64
        || page["complete"].as_bool() != Some(next == through)
        || (end == limit && next != through)
        || records
            .iter()
            .enumerate()
            .any(|(n, r)| r["identity"] != *identity || sequence(r) != Some(start + n as u64 + 1))
        || records.last().is_some_and(|r| cursor_of(r) != *next)
    {
        return Err(cursor_error());
    }
    let key = format!("received_admission:{host}:{conv}:{run}");
    let binding = format!("received_run_owner:{conv}:{}", json!(run));
    let owner = json!([host, identity]);
    let accepted = store
        .with_write_tx(|tx| {
            if tx.get_kv(&binding)?.is_some_and(|v| v != owner) {
                return Ok(false);
            }
            let current = tx.get_kv(&key)?.unwrap_or_else(|| zero_cursor(identity));
            if current["identity"] != *identity {
                return Ok(false);
            }
            if sequence(&current).unwrap_or(0) >= end {
                return Ok(current == *next || sequence(&current) > Some(end));
            }
            if current != *after {
                return Ok(false);
            }
            tx.set_kv(&binding, &owner)?;
            for r in records {
                if let Some(id) = r["assistant_message_id"].as_str() {
                    let mut admitted = identity.clone();
                    admitted["assistant_message_id"] = json!(id);
                    tx.set_kv(
                        &format!("received_message_owner:{conv}:{}", json!([host, &admitted])),
                        &admitted,
                    )?;
                }
            }
            tx.set_kv(&key, next)?;
            Ok(true)
        })
        .map_err(|e| ("storage_error", e.to_string()))?;
    if !accepted {
        return Err(cursor_error());
    }
    Ok(next.clone())
}

pub(super) fn dispatch_local_run_assistant_journal_heads(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let conv_id = args
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
    let run_id = args
        .get("run_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    let after = args["after_message_id"].as_str().unwrap_or("");
    let limit = args["limit"].as_u64().unwrap_or(64).clamp(1, 64) as usize;
    let mut heads = store
        .get_kv(&format!("journal_heads_by_conv:{conv_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    if let Some(old) = store
        .get_kv(&format!("journal_head:{conv_id}:{run_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?
    {
        if !heads.iter().any(|v| v["identity"] == old["identity"]) {
            heads.push(old);
        }
    }
    heads.retain(|v| {
        v.pointer("/identity/conversation_id")
            .and_then(Value::as_str)
            == Some(conv_id)
            && v.pointer("/identity/run_id").and_then(Value::as_str) == Some(run_id)
            && v.pointer("/identity/assistant_message_id")
                .and_then(Value::as_str)
                .is_some_and(|id| id > after)
    });
    heads.sort_by(|a, b| {
        a.pointer("/identity/assistant_message_id")
            .and_then(Value::as_str)
            .cmp(
                &b.pointer("/identity/assistant_message_id")
                    .and_then(Value::as_str),
            )
    });
    heads.truncate(limit);
    Ok(Value::Array(heads))
}

pub(super) fn dispatch_local_assistant_journal_head(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let identity = args
        .get("identity")
        .ok_or(("invalid_argument", "missing 'identity'".into()))?;
    let conv_id = identity
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let run_id = identity
        .get("run_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if let Some(cur) = store
        .get_kv(&format!("journal_head:{conv_id}:{run_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?
    {
        if cur["identity"] == *identity {
            return Ok(cur);
        }
    }
    if let Some(head) = store
        .get_kv(&format!("journal_heads_by_conv:{conv_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?
        .and_then(|v| {
            v.as_array()?
                .iter()
                .find(|h| h["identity"] == *identity)
                .cloned()
        })
    {
        return Ok(head);
    }
    Ok(json!({
        "identity": identity,
        "sequence": "0",
        "record_digest": "0".repeat(64)
    }))
}

pub(super) fn dispatch_open_assistant_journal_snapshot(
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let at = args
        .get("at")
        .cloned()
        .ok_or(("invalid_argument", "missing 'at'".into()))?;
    Ok(json!({
        "snapshot_id": new_id(),
        "at": at
    }))
}

pub(super) fn dispatch_read_assistant_journal(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let identity = &args["through"]["identity"];
    let conv = identity["conversation_id"]
        .as_str()
        .ok_or_else(cursor_error)?;
    let run = identity["run_id"].as_str().ok_or_else(cursor_error)?;
    let mut records = store
        .list_module_records_with_prefix::<Value>(
            "assistant_journal_record",
            &format!("{conv}:{run}:"),
        )
        .map_err(|e| ("storage_error", e.to_string()))?;
    if records.is_empty() {
        records = store
            .get_kv(&format!("journal_records:{conv}:{run}"))
            .map_err(|e| ("storage_error", e.to_string()))?
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
    }
    read_record_page(args, records, false)
}

pub(super) fn dispatch_read_assistant_journal_record_chunk(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let identity = args
        .pointer("/snapshot/at/identity")
        .or_else(|| args.get("identity"));
    let conv_id = identity
        .and_then(|i| i.get("conversation_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let run_id = identity
        .and_then(|i| i.get("run_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let part_id = args.get("part_id").and_then(|v| v.as_str()).unwrap_or("");
    let field = args
        .pointer("/content/field")
        .and_then(|v| v.as_str())
        .unwrap_or(part_id);
    let root = args
        .pointer("/content/content_root")
        .and_then(Value::as_str)
        .ok_or_else(cursor_error)?;
    let want: usize = args
        .pointer("/content/utf8_bytes")
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .ok_or_else(cursor_error)?;
    if args["chunk_index"] != "0" && args["chunk_index"] != 0 {
        return Err(cursor_error());
    }
    let owner = store
        .get_module_record::<Value>(
            "assistant_journal_part",
            &format!("{conv_id}:{run_id}:{part_id}"),
        )
        .map_err(|e| ("storage_error", e.to_string()))?;
    if owner.as_ref().and_then(|head| head.get("identity")) != identity || identity.is_none() {
        return Err(cursor_error());
    }
    let stored = store
        .get_kv(&format!(
            "assistant_journal_content_by_root:{conv_id}:{run_id}:{part_id}:{field}:{root}"
        ))
        .map_err(|e| ("storage_error", e.to_string()))?;
    let stored = match stored {
        Some(v) => Some(v),
        None => store
            .get_kv(&format!(
                "assistant_journal_content:{conv_id}:{run_id}:{part_id}:{field}"
            ))
            .map_err(|e| ("storage_error", e.to_string()))?,
    };
    let text = stored
        .as_ref()
        .and_then(|v| v["text"].as_str())
        .and_then(|s| s.get(..want))
        .ok_or_else(cursor_error)?;
    let digest = sha256_hex(text.as_bytes());
    if digest != root {
        return Err((
            "snapshot_unavailable",
            "requested journal bytes are no longer retained".into(),
        ));
    }
    let b64 = encode_std_base64(text.as_bytes());
    Ok(json!({
        "digest": digest,
        "utf8_bytes": text.len().to_string(),
        "data_base64": b64
    }))
}

fn encode_std_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn remote_owner<'a>(
    args: &'a Value,
    identity: &'a Value,
) -> JournalResult<(&'a str, &'a str, &'a str, &'a str)> {
    let host = args
        .get("source_host_id")
        .or_else(|| args.get("sourceHostID"))
        .and_then(Value::as_str);
    let required = |v: Option<&'a str>| v.filter(|s| !s.is_empty()).ok_or_else(cursor_error);
    required(identity["source_store_epoch"].as_str())?;
    Ok((
        required(host)?,
        required(identity["conversation_id"].as_str())?,
        required(identity["run_id"].as_str())?,
        required(identity["assistant_message_id"].as_str())?,
    ))
}

fn valid_admission(
    get: impl Fn(&str) -> Result<Option<Value>, nola_store::StoreError>,
    host: &str,
    identity: &Value,
) -> Result<bool, nola_store::StoreError> {
    let conv = identity["conversation_id"].as_str().unwrap_or("");
    let run = identity["run_id"].as_str().unwrap_or("");
    if get(&format!(
        "received_message_owner:{conv}:{}",
        json!([host, identity])
    ))?
    .as_ref()
        == Some(identity)
    {
        return Ok(true);
    }
    let admission = get(&format!("received_admission:{host}:{conv}:{run}"))?;
    Ok(
        admission
            .is_some_and(|v| v["identity"] == *identity && sequence(&v).is_some_and(|s| s > 0)),
    )
}

fn reception_cursor(
    get: impl Fn(&str) -> Result<Option<Value>, nola_store::StoreError>,
    host: &str,
    identity: &Value,
) -> Result<Value, nola_store::StoreError> {
    let key = serde_json::to_string(&(host, identity))?;
    let conv = identity["conversation_id"].as_str().unwrap_or("");
    if let Some(cursor) = get(&format!("received_journal_owner:{conv}:{key}"))? {
        return Ok(cursor);
    }
    let run = identity["run_id"].as_str().unwrap_or("");
    let old = get(&format!("received_journal:{host}:{conv}:{run}"))?;
    Ok(old
        .filter(|v| v["identity"] == *identity)
        .unwrap_or_else(|| zero_cursor(identity)))
}

fn checked_reception_cursor(store: &Store, host: &str, identity: &Value) -> JournalResult<Value> {
    if !valid_admission(|key| store.get_kv(key), host, identity)
        .map_err(|e| ("storage_error", e.to_string()))?
    {
        return Err(cursor_error());
    }
    reception_cursor(|key| store.get_kv(key), host, identity)
        .map_err(|e| ("storage_error", e.to_string()))
}

pub(super) fn dispatch_assistant_journal_reception_state(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let through = &args["through"];
    let identity = &through["identity"];
    let (host, _, _, _) = remote_owner(args, identity)?;
    let end = sequence(through).ok_or_else(cursor_error)?;
    let current = checked_reception_cursor(store, host, identity)?;
    let start = sequence(&current).ok_or_else(cursor_error)?;
    if start == end && current != *through {
        return Err(cursor_error());
    }
    Ok(json!({"after":current, "complete":start >= end}))
}

pub(super) fn decode_std_base64(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Some(out)
}

fn stage_key(host: &str, identity: &Value, part: &str, body: &Value) -> String {
    let conv = identity["conversation_id"].as_str().unwrap_or("");
    format!(
        "journal_stage:{conv}:{}",
        json!([host, identity, part, body["field"], body["content_root"]])
    )
}

pub(super) fn stage_remote_journal_content(store: &Store, input: &Value) -> JournalResult<Value> {
    let record = &input["record"];
    let identity = &record["header"]["identity"];
    let (host, _, _, _) = remote_owner(input, identity)?;
    let part = input["part_id"].as_str().ok_or_else(cursor_error)?;
    let content = &input["content"];
    if record.pointer("/batch/head/identity") != Some(identity)
        || record["batch"]["part_id"] != part
        || !record["batch"]["head"]["bodies"]
            .as_array()
            .is_some_and(|refs| refs.contains(content))
        || input
            .pointer("/expected_prefix/chunk_count")
            .and_then(Value::as_str)
            != Some("0")
        || content["chunk_count"] != "1"
    {
        return Err(cursor_error());
    }
    let chunks = input["chunks"]
        .as_array()
        .filter(|v| v.len() == 1)
        .ok_or_else(cursor_error)?;
    let chunk = &chunks[0];
    let bytes = decode_std_base64(chunk["data_base64"].as_str().ok_or_else(cursor_error)?)
        .ok_or_else(cursor_error)?;
    let digest = sha256_hex(&bytes);
    let length = bytes.len();
    if content["utf8_bytes"] != length.to_string()
        || chunk["utf8_bytes"] != content["utf8_bytes"]
        || content["content_root"] != digest
        || chunk["digest"] != digest
    {
        return Err(cursor_error());
    }
    let text = String::from_utf8(bytes).map_err(|_| cursor_error())?;
    let seq = sequence(&record["header"]).ok_or_else(cursor_error)?;
    let ok = store
        .with_write_tx(|tx| {
            if !valid_admission(|key| tx.get_kv(key), host, identity)? {
                return Ok(false);
            }
            if sequence(&reception_cursor(|key| tx.get_kv(key), host, identity)?) < Some(seq) {
                tx.set_kv(
                    &stage_key(host, identity, part, content),
                    &json!({"text":text,"sha256":digest,"total_utf8_bytes":length}),
                )?;
            }
            Ok(true)
        })
        .map_err(|e| ("storage_error", e.to_string()))?;
    if !ok {
        return Err(cursor_error());
    }
    Ok(content.clone())
}

pub(super) fn dispatch_next_assistant_journal_content(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let record = args.get("record").unwrap_or(&Value::Null);
    let identity = record.pointer("/header/identity").unwrap_or(&Value::Null);
    let conv_id = identity
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let run_id = identity
        .get("run_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let (host, _, _, _) = remote_owner(args, identity)?;
    let seq = sequence(&record["header"]).ok_or_else(cursor_error)?;
    let current = checked_reception_cursor(store, host, identity)?;
    if sequence(&current) >= Some(seq) {
        return Ok(Value::Null);
    }
    let Some(head) = record.pointer("/batch/head") else {
        return Ok(Value::Null);
    };
    let part_id = head.get("part_id").and_then(|v| v.as_str()).unwrap_or("");
    if part_id.is_empty() || conv_id.is_empty() || run_id.is_empty() {
        return Ok(Value::Null);
    }
    if let Some(bodies) = head.get("bodies").and_then(|v| v.as_array()) {
        for body in bodies {
            let field = body
                .get("field")
                .and_then(|v| v.as_str())
                .unwrap_or(part_id);
            let target_bytes = body
                .get("utf8_bytes")
                .and_then(|v| {
                    v.as_str()
                        .and_then(|s| s.parse::<u64>().ok())
                        .or_else(|| v.as_u64())
                })
                .unwrap_or(0);
            if target_bytes == 0 {
                continue;
            }
            let content_key =
                format!("assistant_journal_content:{conv_id}:{run_id}:{part_id}:{field}");
            let staged = store
                .get_kv(&content_key)
                .map_err(|e| ("storage_error", e.to_string()))?;
            let complete = staged.as_ref().is_some_and(|v| {
                v["sha256"] == body["content_root"]
                    && v["total_utf8_bytes"].as_u64() == Some(target_bytes)
            });
            if !complete
                && store
                    .get_kv(&stage_key(host, identity, part_id, body))
                    .map_err(|e| ("storage_error", e.to_string()))?
                    .is_none()
            {
                let gen = body
                    .get("content_generation")
                    .and_then(|v| v.as_str())
                    .unwrap_or("1");
                return Ok(json!({
                    "part_id": part_id,
                    "content": body,
                    "expected_prefix": {
                        "field": field,
                        "content_generation": gen,
                        "utf8_bytes": "0",
                        "chunk_count": "0",
                        "content_root": "0".repeat(64)
                    }
                }));
            }
        }
    }
    Ok(Value::Null)
}

pub(super) fn dispatch_receive_assistant_journal_record(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let record = &args["record"];
    let header = &record["header"];
    let identity = &header["identity"];
    let (host, conv, run, assistant) = remote_owner(args, identity)?;
    let head = &record["batch"]["head"];
    let part = head["part_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(cursor_error)?;
    if head["identity"] != *identity || record["batch"]["part_id"] != part {
        return Err(cursor_error());
    }
    let seq = sequence(header)
        .filter(|s| *s > 0)
        .ok_or_else(cursor_error)?;
    let cursor = cursor_of(header);
    let batch = sha256_hex(canonical_json_value(head).to_string().as_bytes());
    let prev = header["previous_record_digest"]
        .as_str()
        .ok_or_else(cursor_error)?;
    if header["operation_batch_digest"] != batch
        || header["record_digest"] != sha256_hex(format!("{prev}:{seq}:{batch}").as_bytes())
    {
        return Err(cursor_error());
    }
    let applied = store
        .with_write_tx(|tx| {
            if !valid_admission(|key| tx.get_kv(key), host, identity)? {
                return Ok(None);
            }
            let current = reception_cursor(|key| tx.get_kv(key), host, identity)?;
            let position = sequence(&current).unwrap_or(0);
            if position >= seq {
                return Ok((position > seq || cursor == current).then_some(false));
            }
            if seq == position + 1 && current["record_digest"] != prev {
                return Ok(None);
            }
            let part_key = format!("{conv}:{run}:{assistant}:{part}");
            if tx
                .get_module_record::<Value>("assistant_journal_part", &part_key)?
                .is_some_and(|p| p["identity"] != *identity)
            {
                return Ok(None);
            }
            let mut bodies = Vec::new();
            for body in head["bodies"].as_array().into_iter().flatten() {
                let Some(field) = body["field"].as_str() else {
                    return Ok(None);
                };
                let key = format!("assistant_journal_content:{conv}:{run}:{part}:{field}");
                let staging = stage_key(host, identity, part, body);
                let payload =
                    if body["utf8_bytes"] == "0" && body["content_root"] == sha256_hex(b"") {
                        json!({"text":"","sha256":body["content_root"],"total_utf8_bytes":0})
                    } else if let Some(staged) = tx.get_kv(&staging)? {
                        staged
                    } else if let Some(existing) = tx
                        .get_kv(&key)?
                        .filter(|v| v["sha256"] == body["content_root"])
                    {
                        existing
                    } else {
                        return Ok(None);
                    };
                bodies.push((key, staging, payload));
            }
            for (key, staging, payload) in bodies {
                tx.set_kv(&key, &payload)?;
                tx.delete_kv(&staging)?;
            }
            tx.put_module_record("assistant_journal_part", &part_key, head)?;
            let key = serde_json::to_string(&(host, identity))?;
            tx.set_kv(&format!("received_journal_owner:{conv}:{key}"), &cursor)?;
            tx.set_kv(&format!("journal_head:{conv}:{run}"), &cursor)?;
            let heads_key = format!("journal_heads_by_conv:{conv}");
            let mut heads = tx
                .get_kv(&heads_key)?
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            heads.retain(|h| h["identity"] != *identity);
            heads.push(cursor.clone());
            tx.set_kv(&heads_key, &json!(heads))?;
            Ok(Some(true))
        })
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or_else(cursor_error)?;
    Ok(json!({"applied":applied,"cursor":cursor}))
}

pub(super) fn dispatch_local_assistant_run_terminal_seal(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let conv_id = args
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
    let run_id = args
        .get("run_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    let found = store
        .get_kv(&format!("run_terminal_seal:{conv_id}:{run_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?;
    Ok(found.unwrap_or(Value::Null))
}

pub(super) fn dispatch_read_local_assistant_run_terminal_manifest(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let seal = args
        .get("seal")
        .cloned()
        .ok_or(("invalid_argument", "missing 'seal'".into()))?;
    let after_entry = args
        .get("after_entry")
        .and_then(|v| v.as_str())
        .unwrap_or("0")
        .to_string();
    let conv_id = seal
        .pointer("/identity/conversation_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let run_id = seal
        .pointer("/identity/run_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let entries = store
        .get_kv(&format!("run_terminal_manifest:{conv_id}:{run_id}"))
        .ok()
        .flatten()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let next_entry = entries.len().to_string();
    Ok(json!({
        "seal": seal,
        "after_entry": after_entry,
        "next_entry": next_entry,
        "complete": true,
        "entries": entries
    }))
}

pub(super) fn dispatch_load_run_delivery_ownership(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let run_id = args
        .get("run_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    let run = store
        .get_kv(&format!("committed_run:{run_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?;
    let consumed: HashSet<String> = run
        .as_ref()
        .and_then(|r| r.get("consumed_request_ids"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let owners: Vec<Value> = run
        .as_ref()
        .and_then(|r| r.get("requests"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|r| {
                    let rid = r.get("request_id").and_then(|v| v.as_str()).unwrap_or("");
                    !consumed.contains(rid)
                })
                .map(|r| {
                    json!({
                        "request_id": r.get("request_id").cloned().unwrap_or(Value::Null),
                        "effect_id": r.get("effect_id").cloned().unwrap_or(Value::Null),
                        "delivery": r.get("delivery").cloned().unwrap_or(Value::Null)
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(json!({
        "run_id": run_id,
        "owners": owners
    }))
}

pub(super) fn dispatch_load_runtime_effect_work_schedule(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let now = input
        .get("now_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(now_ms);
    let conv_ids: Vec<String> = input
        .get("conversation_ids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut ready_runs = Vec::new();
    let mut next_wake: Option<i64> = None;
    for conv_id in conv_ids {
        let Some(active) = lookup_active_run(store, &conv_id) else {
            continue;
        };
        let Some(run_id) = active.get("run_id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(run) = store
            .get_kv(&format!("committed_run:{run_id}"))
            .ok()
            .flatten()
        else {
            continue;
        };
        let consumed: HashSet<String> = run
            .get("consumed_request_ids")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(ToString::to_string))
                    .collect()
            })
            .unwrap_or_default();
        if interrupted_model_request(&run).is_some_and(|r| !model_delivery_never_started(&run, r)) {
            continue;
        }
        if let Some(reqs) = run.get("requests").and_then(|v| v.as_array()) {
            let mut has_unleased = false;
            let mut has_expired = false;
            let mut earliest_expiry: Option<i64> = None;
            for r in reqs {
                let rid = r.get("request_id").and_then(|v| v.as_str()).unwrap_or("");
                if consumed.contains(rid) {
                    continue;
                }
                match r.get("delivery").and_then(|d| d.as_object()) {
                    None => has_unleased = true,
                    Some(del) => {
                        let exp = del
                            .get("lease_expires_at_ms")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        if now >= exp {
                            has_expired = true;
                        } else {
                            earliest_expiry = Some(earliest_expiry.map_or(exp, |e| e.min(exp)));
                        }
                    }
                }
            }
            if has_unleased {
                ready_runs.push(
                    json!({"conversation_id": conv_id, "run_id": run_id, "reason": "pending"}),
                );
            } else if has_expired {
                ready_runs.push(json!({"conversation_id": conv_id, "run_id": run_id, "reason": "recover_expired_lease"}));
            } else if let Some(exp) = earliest_expiry {
                next_wake = Some(next_wake.map_or(exp, |w| w.min(exp)));
            }
        }
    }
    Ok(json!({
        "runs": ready_runs,
        "next_wake_at_ms": next_wake.map(|w| w.to_string())
    }))
}

pub(super) fn dispatch_recover_expired_run_deliveries(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let run_id = args
        .get("expected_run_id")
        .or_else(|| args.get("run_id"))
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'expected_run_id'".into()))?;
    let now = args
        .get("interrupted_at_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(now_ms);
    let key = format!("committed_run:{run_id}");
    let mut run = store
        .get_kv(&key)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or(("not_found", format!("committed run '{run_id}' not found")))?;
    committed_owner(&run, args)?;
    if run_is_terminal(&run) || interrupted_model_request(&run).is_some() {
        return Ok(json!({"ok": true, "run_id": run_id, "recovered_count": 0}));
    }
    let consumed: HashSet<String> = run
        .get("consumed_request_ids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let started_attempts: HashSet<String> = run
        .get("started_attempt_request_ids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let mut recovered = 0u64;
    if let Some(reqs) = run.get_mut("requests").and_then(|v| v.as_array_mut()) {
        for r in reqs.iter_mut() {
            let rid = r.get("request_id").and_then(|v| v.as_str()).unwrap_or("");
            if consumed.contains(rid) {
                continue;
            }
            let expired = r
                .pointer("/delivery/lease_expires_at_ms")
                .and_then(|v| v.as_i64())
                .is_some_and(|exp| now >= exp);
            if expired {
                let was_started = started_attempts.contains(rid);
                if let Some(obj) = r.as_object_mut() {
                    obj.insert("attempt_id".into(), json!(new_id()));
                    if was_started {
                        obj.insert("attempt_started".into(), json!(true));
                    }
                    obj.insert("lease_id".into(), Value::Null);
                    obj.insert("delivery".into(), Value::Null);
                }
                recovered += 1;
            }
        }
    }
    store
        .set_kv(&key, &run)
        .map_err(|e| ("storage_error", e.to_string()))?;
    Ok(json!({
        "ok": true,
        "run_id": run_id,
        "recovered_count": recovered
    }))
}

pub(super) fn dispatch_load_host_execution_state(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let conv_id = args
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
    let active = lookup_active_run(store, conv_id);
    let run = active
        .as_ref()
        .and_then(|a| a.get("run_id").and_then(|v| v.as_str()))
        .and_then(|rid| store.get_kv(&format!("committed_run:{rid}")).ok().flatten());
    let session_id = run
        .as_ref()
        .and_then(|r| r.get("session_id").and_then(|v| v.as_str()))
        .unwrap_or(conv_id);
    let turn_id = run
        .as_ref()
        .and_then(|r| r.get("turn_id"))
        .cloned()
        .unwrap_or(Value::Null);
    let turn_status = run
        .as_ref()
        .and_then(|r| r.get("turn_status").and_then(|v| v.as_str()))
        .unwrap_or("idle");
    let perm_rev = run
        .as_ref()
        .and_then(|r| {
            r.get("permission_projection_revision")
                .and_then(|v| v.as_u64())
        })
        .unwrap_or(1);
    let seq = run
        .as_ref()
        .and_then(|r| r.get("sequence").and_then(|v| v.as_u64()))
        .unwrap_or(1);
    Ok(json!({
        "conversation_id": conv_id,
        "control": {
            "session_id": session_id,
            "revision": seq,
            "active_turn_id": turn_id,
            "turn_status": turn_status,
            "permission_projection_revision": perm_rev,
            "last_event_cursor": {"sequence": seq}
        }
    }))
}

pub(super) fn dispatch_heartbeat_effect_delivery(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let run_id = input
        .get("run_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'run_id'".into()))?;
    let attempt_id = input
        .get("attempt_id")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let requested_exp = input
        .get("requested_lease_expires_at_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or_else(|| now_ms() + 240_000);
    let key = format!("committed_run:{run_id}");
    let mut run = store
        .get_kv(&key)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or(("not_found", format!("committed run '{run_id}' not found")))?;
    if let Some(reqs) = run.get_mut("requests").and_then(|v| v.as_array_mut()) {
        for r in reqs.iter_mut() {
            if r.get("attempt_id").and_then(|v| v.as_str()) == Some(attempt_id) {
                if let Some(del) = r.get_mut("delivery").and_then(|v| v.as_object_mut()) {
                    del.insert("lease_expires_at_ms".into(), json!(requested_exp));
                }
            }
        }
    }
    store
        .set_kv(&key, &run)
        .map_err(|e| ("storage_error", e.to_string()))?;
    Ok(json!({
        "ok": true,
        "run_id": run_id,
        "attempt_id": attempt_id,
        "lease_expires_at_ms": requested_exp
    }))
}

pub(super) fn dispatch_inspect_run_process_owners(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let conv_id = args
        .get("conversation_id")
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
    let run_id = args
        .get("expected_run_id")
        .or_else(|| args.get("run_id"))
        .and_then(|v| v.as_str())
        .ok_or(("invalid_argument", "missing 'expected_run_id'".into()))?;
    let inv = store
        .get_kv(&format!("exact_run_invocation:{conv_id}:{run_id}"))
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or((
            "not_found",
            format!("exact run invocation '{run_id}' not found"),
        ))?;
    Ok(json!({
        "conversation_id": conv_id,
        "run_id": run_id,
        "assistant_message_id": inv.get("assistant_message_id").cloned().unwrap_or(Value::Null),
        "invocation_config_digest": inv.get("invocation_config_digest").cloned().unwrap_or(Value::Null),
        "host_invocation": inv.get("host_invocation").cloned().unwrap_or_else(|| json!({})),
        "has_session_lease": false,
        "process_owners": [],
        "deliveries": []
    }))
}

#[cfg(test)]
mod terminal_seal_tests {
    use super::*;

    #[test]
    fn build_and_store_terminal_seal_clears_current_run_and_active_runs() {
        let store = Store::open_in_memory().unwrap();
        let conv_id = "conv-seal-clear-test";
        let run_id = "run-seal-1";
        register_active_run(
            &store,
            conv_id,
            json!({
                "conversation_id": conv_id,
                "run_id": run_id,
                "assistant_message_id": "asst-1"
            }),
        );
        assert!(super::super::foreground_run(&store, conv_id).unwrap().is_some());

        let run = json!({
            "conversation_id": conv_id,
            "run_id": run_id,
            "assistant_message_id": "asst-1"
        });
        let _seal = build_and_store_terminal_seal(&store, &run, "completed");

        assert!(
            lookup_active_run(&store, conv_id).is_none(),
            "terminal seal must clear ACTIVE_RUNS and current_run KV"
        );
        assert_eq!(
            store.get_kv(&format!("current_run:{conv_id}")).unwrap(),
            Some(Value::Null)
        );
        let child = json!({"task_id":"child", "parent_session_id":conv_id, "status":"running"});
        store.put_module_record("durable_task", "child", &child).unwrap();
        assert!(super::super::foreground_run(&store, conv_id).unwrap().is_none());
        // An interrupted cleanup may leave the owner pointer behind its seal.
        store.set_kv(&format!("current_run:{conv_id}"), &run).unwrap();
        assert!(super::super::foreground_run(&store, conv_id).unwrap().is_none());
        let replacement = json!({"conversation_id":conv_id, "run_id":"new", "kind":"local"});
        store.set_kv(&format!("current_run:{conv_id}"), &replacement).unwrap();
        let active = super::super::foreground_run(&store, conv_id).unwrap().unwrap();
        assert_eq!(active["run_id"], "new");
        assert_eq!(active["kind"], "conversation");
    }
}

#[cfg(test)]
mod journal_replication_tests {
    use super::*;

    #[test]
    fn journal_pages_replay_exact_content_and_preserve_the_owner() {
        let source = Store::open_in_memory().unwrap();
        let replica = Store::open_in_memory().unwrap();
        let identity = journal_identity_value(&source, "c", "r", "a");
        let zero = zero_cursor(&identity);
        let mut run = json!({"conversation_id":"c","run_id":"r","assistant_message_id":"a","journal_identity":identity});
        let mut cursors = vec![];
        for i in 0..35 {
            let field = if i < 2 {
                "shared".to_string()
            } else {
                format!("part-{i}")
            };
            let text = if i == 0 { "甲" } else { "乙" }.to_string();
            cursors.push(publish_journal_part(
                &source,
                &mut run,
                &field,
                i,
                "text",
                json!({"is_final":true}),
                &[("markdown", text)],
            ));
        }
        let admission = json!({"identity":identity,"sequence":"1","record_digest":"1".repeat(64)});
        let mut record = admission.clone();
        record["assistant_message_id"] = json!("a");
        let admissions = json!({"after":zero,"through":admission,"next":admission,"complete":true,"records":[record]});
        let input = json!({"source_host_id":"h","page":admissions});
        dispatch_receive_run_message_admissions(&replica, &input).unwrap();
        dispatch_receive_run_message_admissions(&replica, &input).unwrap();
        let mut other = input.clone();
        other["source_host_id"] = json!("other");
        assert!(dispatch_receive_run_message_admissions(&replica, &other).is_err());

        let mut after = zero.clone();
        let end = cursors.last().unwrap();
        let mut visited = 0;
        while after != *end {
            let page = dispatch_read_assistant_journal(
                &source,
                &json!({"after":after,"through":end,"max_records":32}),
            )
            .unwrap();
            let records = page["records"].as_array().unwrap();
            assert_eq!(records.len(), if visited == 0 { 32 } else { 3 });
            assert_eq!(page["next"], cursor_of(&records.last().unwrap()["header"]));
            for record in records {
                let fields = json!({"record":record,"source_host_id":"h"});
                let need = dispatch_next_assistant_journal_content(&replica, &fields).unwrap();
                let body = &need["content"];
                let part = &need["part_id"];
                let cursor = cursor_of(&record["header"]);
                // Use the actual issued chunk for the current immutable source reference.
                let chunk = dispatch_read_assistant_journal_record_chunk(
                    &source,
                    &json!({"snapshot":{"at":cursor},"part_id":part,"content":body,"chunk_index":"0"}),
                );
                let chunk = chunk.unwrap();
                let stage = json!({"source_host_id":"h","record":record,"content":body,"part_id":part,"expected_prefix":need["expected_prefix"],"chunks":[chunk]});
                let mut invalid = stage.clone();
                invalid["chunks"][0]["digest"] = json!("wrong");
                assert!(stage_remote_journal_content(&replica, &invalid).is_err());
                stage_remote_journal_content(&replica, &stage).unwrap();
                stage_remote_journal_content(&replica, &stage).unwrap();
                assert!(dispatch_next_assistant_journal_content(&replica, &fields)
                    .unwrap()
                    .is_null());
                assert_eq!(
                    dispatch_receive_assistant_journal_record(&replica, &fields).unwrap()
                        ["applied"],
                    true
                );
                assert_eq!(
                    dispatch_receive_assistant_journal_record(&replica, &fields).unwrap()
                        ["applied"],
                    false
                );
                visited += 1;
            }
            after = page["next"].clone();
            assert_eq!(page["complete"], after == *end);
        }
        assert_eq!(
            replica
                .get_kv("assistant_journal_content:c:r:shared:markdown")
                .unwrap()
                .unwrap()["text"],
            "乙"
        );
        let historical = dispatch_assistant_journal_reception_state(
            &replica,
            &json!({"through":cursors[0],"source_host_id":"h"}),
        )
        .unwrap();
        assert_eq!(historical["after"], *end);
        assert_eq!(historical["complete"], true);
        let mut foreign = end.clone();
        foreign["identity"]["assistant_message_id"] = json!("other");
        assert!(
            dispatch_read_assistant_journal(&source, &json!({"after":zero,"through":foreign}))
                .is_err()
        );
        assert!(dispatch_assistant_journal_reception_state(
            &replica,
            &json!({"through":foreign,"source_host_id":"h"})
        )
        .is_err());
        assert!(dispatch_read_assistant_journal(
            &source,
            &json!({"after":zero,"through":end,"max_encoded_bytes":8})
        )
        .is_err());
        let replaced = publish_journal_part(&source, &mut run, "stream", 36, "text",
            json!({"is_final":false}), &[("markdown", "one".into())]);
        let latest = publish_journal_part(&source, &mut run, "stream", 36, "text",
            json!({"is_final":true}), &[("markdown", "two".into())]);
        let stale_page = dispatch_read_assistant_journal(&source,
            &json!({"after":end,"through":replaced})).unwrap();
        assert_eq!(stale_page["status"], "snapshot_required");
        let replacement = dispatch_read_assistant_journal(&source,
            &json!({"after":end,"through":latest})).unwrap();
        assert_eq!(replacement["complete"], true);
        assert_eq!(replacement["records"].as_array().unwrap().len(), 1);
        assert_eq!(replacement["next"], latest);
    }

    #[test]
    fn finish_device_tool_rejects_malformed_run_without_panicking() {
        let mut bad_completed = json!({
            "completed_tools": "not-an-array",
            "requests": []
        });
        let err = finish_device_tool(&mut bad_completed, json!({"call_id": "c1"}))
            .expect_err("malformed completed_tools must return Err instead of panicking");
        assert_eq!(err.0, "storage_error");

        let mut non_object = json!("corrupt");
        let err = finish_device_tool(&mut non_object, json!({"call_id": "c1"}))
            .expect_err("non-object run must return Err instead of panicking");
        assert_eq!(err.0, "storage_error");

        let mut bad_requests = json!({
            "completed_tools": [],
            "requests": "not-an-array"
        });
        assert!(finish_device_tool(&mut bad_requests, json!({"call_id": "c1"})).is_ok());
    }
}
