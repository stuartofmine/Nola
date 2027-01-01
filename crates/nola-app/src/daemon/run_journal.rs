// SPDX-License-Identifier: AGPL-3.0-only
//! Assistant journals, message admissions and terminal seals.

use crate::json_args::{JsonValueExt, KvExt, StorageErrExt};

use base64::prelude::{Engine as _, BASE64_STANDARD};
use nola_store::{Store, StoreTx};
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};

use super::canonical_json_value;

type JournalResult<T> = Result<T, (&'static str, String)>;
const EMPTY_APPLICATIONS_DIGEST: &str = "e0aeaeba0c6a61c02edcc186902f9b41dd82835d01b780eb0e479cc513ea66dd";

fn ensure_journal_identity(store: &Store, run: &mut Value) -> Value {
    if let Some(id) = run.get("journal_identity").cloned() {
        return id;
    }
    let id = journal_identity_value(store, run.str_or(&["conversation_id"], ""), run.str_or(&["run_id"], ""), run.str_or(&["assistant_message_id"], ""));
    run["journal_identity"] = id.clone();
    id
}

pub(crate) fn journal_identity_value(store: &Store, conv_id: &str, run_id: &str, assistant_msg_id: &str) -> Value {
    json!({
        "source_store_epoch": crate::web_api::ensure_source_store_epoch(store),
        "conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_msg_id
    })
}

pub(crate) fn publish_journal_part(
    store: &Store, run: &mut Value, part_id: &str, position: u64, kind: &str, metadata_data: Value, bodies: &[(&str, String)],
) -> Value {
    let identity = ensure_journal_identity(store, run);
    store.with_write_tx(|tx| publish_journal_part_in_tx(tx, identity, run, part_id, position, kind, metadata_data, bodies))
        .unwrap_or(Value::Null)
}

#[allow(clippy::too_many_arguments)]
fn publish_journal_part_in_tx(
    tx: &StoreTx<'_>, identity: Value, run: &mut Value, part_id: &str, position: u64,
    kind: &str, metadata_data: Value, bodies: &[(&str, String)],
) -> Result<Value, nola_store::StoreError> {
    let conv_id = run.str_or(&["conversation_id"], "").to_string();
    let run_id = run.str_or(&["run_id"], "").to_string();
    let assistant_msg_id = run.str_or(&["assistant_message_id"], "").to_string();
    let jseq = run.u64_any(&["journal_seq"]).unwrap_or(0) + 1;
    run["journal_seq"] = json!(jseq);

    let is_final_part = match kind {
        "text" => metadata_data.bool_any(&["is_final"]).unwrap_or(false),
        _ => metadata_data.str_any(&["state"]).is_some_and(|s| s != "running" && s != "pending"),
    };

    let mut body_refs = Vec::new();
    for (field, text) in bodies {
        let content_key = format!("assistant_journal_content:{conv_id}:{run_id}:{part_id}:{field}");
        let digest = sha256_hex(text.as_bytes());
        let root_key = format!("assistant_journal_content_by_root:{conv_id}:{run_id}:{part_id}:{field}:{digest}");
        tx.set_kv(&content_key, &json!({"text": text}))?;
        let committed = is_final_part || tx.get_kv(&root_key)?.is_some_and(|v| v["committed"] == true);
        tx.set_kv(&root_key, &json!({"text": text, "committed": committed}))?;

        let tracker_key = format!("{part_id}\0{field}");
        let mut tracked = run.get("journal_recent_roots").map(|m| m.str_vec(&[&tracker_key])).unwrap_or_default();
        if tracked.last().map(String::as_str) != Some(root_key.as_str()) { tracked.push(root_key.clone()); }
        let max_keep = if is_final_part { 1 } else { 2 };
        while tracked.len() > max_keep {
            let old = tracked.remove(0);
            if old != root_key && !tx.get_kv(&old)?.is_some_and(|v| v["committed"] == true) {
                tx.delete_kv(&old)?;
            }
        }
        if !run.get("journal_recent_roots").is_some_and(Value::is_object) { run["journal_recent_roots"] = json!({}); }
        if let Some(map) = run.get_mut("journal_recent_roots").and_then(Value::as_object_mut) {
            map.insert(tracker_key, json!(tracked));
        }

        let generation = match *field {
            "tool_artifacts" => jseq,
            "markdown" | "reasoning_summary" => run["journal_stream_generation"].as_u64().unwrap_or(1),
            _ => 1,
        };
        body_refs.push(json!({
            "field": field, "content_generation": generation.to_string(),
            "utf8_bytes": text.len().to_string(), "chunk_count": if text.is_empty() { "0" } else { "1" },
            "content_root": digest
        }));
    }
    let head = json!({
        "identity": identity, "part_id": part_id, "generation": "1",
        "revision": jseq.to_string(), "metadata_revision": jseq.to_string(),
        "order_key": {"section": "transcript", "position": position.to_string()},
        "metadata": {"kind": kind, "data": metadata_data}, "bodies": body_refs
    });
    tx.put_module_record("assistant_journal_part", &format!("{conv_id}:{run_id}:{part_id}"), &head)?;

    let prev_digest = run.str_any(&["journal_last_digest"]).map(ToString::to_string).unwrap_or_else(|| "0".repeat(64));
    let batch_digest = sha256_hex(canonical_json_value(&head).to_string().as_bytes());
    let record_digest = sha256_hex(format!("{prev_digest}:{jseq}:{batch_digest}").as_bytes());
    run["journal_last_digest"] = json!(record_digest);
    let cursor = json!({"identity": identity, "sequence": jseq.to_string(), "record_digest": record_digest});
    let record = json!({
        "header": {
            "protocol_version": 1u16, "identity": identity, "sequence": jseq.to_string(),
            "previous_record_digest": prev_digest, "operation_id": new_id(),
            "source_commit_revision": jseq.to_string(), "operation_batch_digest": batch_digest,
            "record_digest": record_digest
        },
        "batch": {"part_id": part_id, "head": head}
    });
    let record_id = if is_final_part {
        tx.delete_module_record("assistant_journal_record", &format!("{conv_id}:{run_id}:live:{part_id}"))?;
        format!("{conv_id}:{run_id}:{jseq:010}")
    } else {
        format!("{conv_id}:{run_id}:live:{part_id}")
    };
    tx.put_module_record("assistant_journal_record", &record_id, &record)?;
    tx.set_kv(&format!("journal_head:{conv_id}:{run_id}"), &cursor)?;
    if !conv_id.is_empty() {
        let idx_key = format!("journal_heads_by_conv:{conv_id}");
        let mut heads = tx.get_kv(&idx_key)?.and_then(|v| v.as_array().cloned()).unwrap_or_default();
        if let Some(pos) = heads.iter().position(|h| {
            h.pointer("/identity/run_id").and_then(Value::as_str) == Some(run_id.as_str())
                && h.pointer("/identity/assistant_message_id").and_then(Value::as_str) == Some(assistant_msg_id.as_str())
        }) {
            heads[pos] = cursor.clone();
        } else {
            heads.push(cursor.clone());
        }
        tx.set_kv(&idx_key, &Value::Array(heads))?;
    }
    Ok(cursor)
}

pub(super) fn reset_stream_parts(
    store: &Store, run: &mut Value, parts: &[(String, u64, bool)], persisted_key: Option<&str>,
) -> Result<Vec<Value>, nola_store::StoreError> {
    let mut next = run.clone();
    next["journal_stream_generation"] = json!(next["journal_stream_generation"].as_u64().unwrap_or(1).saturating_add(1));
    let identity = ensure_journal_identity(store, &mut next);
    let cursors = store.with_write_tx(|tx| {
        let mut cursors = Vec::new();
        for (id, position, reasoning) in parts {
            let (kind, metadata, field) = if *reasoning {
                ("reasoning", json!({"state": "completed", "title": {"kind": "inline", "value": ""}}), "reasoning_summary")
            } else {
                ("text", json!({"visibility": "public", "is_final": false}), "markdown")
            };
            let restored = if persisted_key.is_some() {
                next[if *reasoning { "journal_reasoning_text" } else { "assistant_text" }].as_str().unwrap_or("").to_owned()
            } else { String::new() };
            cursors.push(publish_journal_part_in_tx(tx, identity.clone(), &mut next, id, *position, kind, metadata, &[(field, restored)])?);
        }
        if let Some(key) = persisted_key { tx.set_kv(key, &next)?; }
        Ok(cursors)
    })?;
    *run = next;
    Ok(cursors)
}

pub(super) fn terminal_digest(conv: &str, run: &str, result: &str, manifest: &str, transition: &str) -> String {
    sha256_hex(format!("{conv}:{run}:{result}:{manifest}:{transition}").as_bytes())
}

pub(super) fn manifest_entry_digest(entry: &Value) -> String {
    sha256_hex(canonical_json_value(entry).to_string().as_bytes())
}

pub(crate) fn build_and_store_terminal_seal(store: &Store, run: &Value, text_part_id: &str) -> Result<Value, nola_store::StoreError> {
    let (conv_id, run_id, assistant_msg_id) = (run.str_or(&["conversation_id"], ""), run.str_or(&["run_id"], ""), run.str_or(&["assistant_message_id"], ""));
    let session_id = run.str_any(&["session_id"]).unwrap_or(conv_id);
    let identity = run.get("journal_identity").cloned().unwrap_or_else(|| journal_identity_value(store, conv_id, run_id, assistant_msg_id));
    let admission = store.kv_opt(&format!("run_admission_head:{conv_id}:{run_id}")).unwrap_or_else(|| {
        json!({"identity": identity, "sequence": "1", "record_digest": sha256_hex(format!("admit:{conv_id}:{run_id}").as_bytes())})
    });
    let seq = run.u64_any(&["sequence"]).unwrap_or(1);
    let completed_at_ms = now_ms();
    let value = match run.str_or(&["status"], "completed") {
        "failed" => json!({
            "kind": "failed",
            "error_ref": run.pointer("/error/code").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).unwrap_or("run_failed"),
            "observed_effect_refs": [], "unknown_effect_refs": []
        }),
        "cancelled" => json!({
            "kind": "cancelled",
            "cancellation_id": run.str_any(&["cancellation_id"]).filter(|s| !s.trim().is_empty()).unwrap_or(run_id),
            "observed_effect_refs": [], "unknown_effect_refs": []
        }),
        "incomplete" => json!({
            "kind": "incomplete", "reason": {"code": "incomplete", "detail": Value::Null},
            "remaining_requirement_refs": ["incomplete"], "obligation_refs": []
        }),
        _ => json!({"kind": "answered", "answer_part_refs": [text_part_id]}),
    };
    let result = json!({
        "result_id": new_id(), "run_id": run_id, "conversation_id": conv_id, "originating_submission_id": run_id,
        "input": {"watermark": "0", "applications_digest": EMPTY_APPLICATIONS_DIGEST},
        "decided_at_revision": seq.to_string(), "decision_event_cursor": seq.to_string(),
        "requirement_revision": "0", "evidence_frontier": seq.to_string(), "value": value
    });
    let result_digest = sha256_hex(canonical_json_value(&result).to_string().as_bytes());
    let head = store.kv_opt(&format!("journal_head:{conv_id}:{run_id}")).unwrap_or_else(|| {
        json!({"identity": identity, "sequence": "1", "record_digest": sha256_hex(format!("head:{conv_id}:{run_id}").as_bytes())})
    });
    let manifest_entry = json!({
        "kind": "assistant", "through": head, "ordinal": 1i64,
        "created_at_ms": run.i64_any(&["created_at_ms"]).unwrap_or(completed_at_ms),
        "state": "completed", "completed_at_ms": completed_at_ms
    });
    let manifest_digest = manifest_entry_digest(&manifest_entry);
    let transition_id = new_id();
    let seal_digest = terminal_digest(conv_id, run_id, &result_digest, &manifest_digest, &transition_id);
    let seal = json!({
        "protocol_version": 1u16, "admission": admission, "identity": identity,
        "core_session_id": session_id, "transition_id": transition_id, "checkpoint_revision": "1",
        "core_revision": seq.to_string(), "event_cursor": seq.to_string(),
        "result": result, "result_digest": result_digest, "completed_at_ms": completed_at_ms,
        "entry_count": "1", "heads_count": "1", "child_receipt_count": "0",
        "manifest_digest": manifest_digest, "seal_digest": seal_digest
    });
    store.with_write_tx(|tx| {
        if conv_id.is_empty() || run_id.is_empty() || tx.conversation_deleted(conv_id)? {
            return Err(nola_store::StoreError::Conflict("terminal owner unavailable".into()));
        }
        let key = format!("run_terminal_seal:{conv_id}:{run_id}");
        if let Some(existing) = tx.get_kv(&key)?.filter(|s| !s.is_null()) {
            if existing["identity"] != identity {
                return Err(nola_store::StoreError::Conflict("terminal identity mismatch".into()));
            }
            clear_matching_run_tx(tx,conv_id,run_id)?;
            return Ok(existing);
        }
        // All evidence becomes visible at once, including the manifest. A
        // reconnect cannot observe a seal with the previous page or no page.
        tx.set_kv(&key, &seal)?;
        tx.set_kv(&format!("run_terminal_manifest:{conv_id}:{run_id}"), &json!([manifest_entry]))?;
        let terminal = format!("run_terminal:{run_id}");
        if tx.get_kv(&terminal)?.is_none_or(|prior| prior.is_null() || prior["conversation_id"] == conv_id) {
            tx.set_kv(&terminal, &json!({
                "conversation_id":conv_id, "run_id":run_id, "assistant_message_id":assistant_msg_id,
                "status":"sealed", "result":result, "result_digest":result_digest, "completed_at_ms":completed_at_ms
            }))?;
        }
        clear_matching_run_tx(tx,conv_id,run_id)?;
        if let Some(occ_id) = run.str_non_empty(&["automation_occurrence_id"]) {
            let akey = format!("automation_exec_state:{occ_id}");
            let mut obs = tx.get_kv(&akey)?.filter(Value::is_object).unwrap_or_else(|| json!({}));
            obs["terminal"] = seal.clone();
            tx.set_kv(&akey, &obs)?;
        }
        Ok(seal)
    })
}

pub(super) fn clear_matching_run_tx(
    tx: &StoreTx<'_>, conv: &str, run: &str,
) -> Result<(), nola_store::StoreError> {
    for ns in ["current_run", "active_run"] {
        let key = format!("{ns}:{conv}");
        if tx.get_kv(&key)?.is_some_and(|value| value["run_id"] == run || value == run) {
            tx.delete_kv(&key)?;
        }
    }
    Ok(())
}

pub(super) fn dispatch_local_run_message_admission_head(store: &Store, args: &Value) -> JournalResult<Value> {
    let conv_id = args.req_str(&["conversation_id"], "invalid_argument", "missing 'conversation_id'")?;
    let run_id = args.req_str(&["run_id"], "invalid_argument", "missing 'run_id'")?;
    Ok(store.kv_opt(&format!("run_admission_head:{conv_id}:{run_id}"))
        .unwrap_or_else(|| zero_cursor(&journal_identity_value(store, conv_id, run_id, &format!("{run_id}:assistant")))))
}

/// How full the context of a chat is, for a device that shows the chat but does not run it.
pub(crate) fn local_context_usage_record(store: &Store, identity: &Value) -> JournalResult<Value> {
    let (conv, run) = (identity["conversation_id"].as_str().unwrap_or(""), identity["run_id"].as_str().unwrap_or(""));
    let admission = store.get_kv(&format!("run_admission_head:{conv}:{run}")).storage_err()?;
    let Some(admission) = admission.filter(|v| v["identity"] == *identity) else { return Ok(Value::Null) };
    if store.get_kv(&format!("session_state:{conv}")).storage_err()?.is_none() { return Ok(Value::Null); }
    let revision = crate::web_api::session_revision(&store.kv_opt(&crate::web_api::session_meta_key(conv)).unwrap_or_default());
    let context = super::build_context_usage_json(store, conv, revision);
    let count = |key: &str| json!(context[key].as_u64().unwrap_or(0).to_string());
    let mut record = json!({
        "protocol_version": 1, "identity": identity, "admission": cursor_of(&admission), "attempt_sequence": "0",
        "event_sequence": store.latest_event_sequence(conv).storage_err()?.max(1).to_string(),
        "usage": {
            "used_tokens": count("used_tokens"), "context_window_tokens": count("context_window_tokens"),
            "prompt_token_limit": count("prompt_token_limit"), "estimated": context["estimated"], "context": context
        }
    });
    record["record_digest"] = json!(sha256_hex(canonical_json_value(&record).to_string().as_bytes()));
    Ok(record)
}

fn remote_context_key(conv: &str) -> String {
    let id = if nola_types::is_session_uuid(conv) { conv.to_ascii_lowercase() } else { conv.to_owned() };
    format!("remote_context_usage:{id}")
}

/// What the computer that runs this chat last said about its context.
pub(crate) fn remote_context_usage(store: &Store, conv: &str) -> Option<Value> {
    store.kv_opt(&remote_context_key(conv)).map(|mut record| record["usage"]["context"].take()).filter(Value::is_object)
}

pub(super) fn dispatch_accept_context_usage_record(store: &Store, args: &Value) -> JournalResult<Value> {
    let record = args.get("record").or_else(|| args.pointer("/input/record")).unwrap_or(&Value::Null);
    let identity = &record["identity"];
    let (host, conv, _, _) = remote_owner(args, identity)?;
    let order = |r: &Value| r["event_sequence"].as_str().and_then(|v| v.parse::<u64>().ok());
    let at = order(record).ok_or_else(cursor_error)?;
    if record["protocol_version"] != 1 || record["admission"]["identity"] != *identity || !record["usage"]["context"].is_object() {
        return Err(cursor_error());
    }
    let accepted = store.with_write_tx(|tx| {
        let source = nola_store::db::ConversationSourceOwner::remote(host, identity["source_store_epoch"].as_str().unwrap_or_default());
        if tx.snapshot().conversation_source_owner(conv)? != source { return Ok(false); }
        let key = remote_context_key(conv);
        let newer = tx.get_kv(&key)?.is_some_and(|old| old["identity"]["source_store_epoch"] == identity["source_store_epoch"]
            && order(&old).is_some_and(|seen| seen > at));
        if !newer { tx.set_kv(&key, record)?; }
        Ok(true)
    }).storage_err()?;
    if accepted { Ok(record.clone()) } else { Err(cursor_error()) }
}

fn cursor_error() -> (&'static str, String) { ("invalid_argument", "journal owner, cursor or page mismatch".into()) }

fn sequence(value: &Value) -> Option<u64> {
    let seq = value.get("sequence")?;
    seq.as_u64().or_else(|| {
        let text = seq.as_str()?;
        let n = text.parse::<u64>().ok()?;
        (n.to_string() == text).then_some(n)
    })
}

fn cursor_of(h: &Value) -> Value { json!({"identity": h["identity"], "sequence": h["sequence"], "record_digest": h["record_digest"]}) }
fn zero_cursor(identity: &Value) -> Value { json!({"identity": identity, "sequence": "0", "record_digest": "0".repeat(64)}) }
fn record_head(record: &Value, admissions: bool) -> &Value { if admissions { record } else { &record["header"] } }

fn read_record_page(args: &Value, mut records: Vec<Value>, admissions: bool) -> JournalResult<Value> {
    let (after, through) = (&args["after"], &args["through"]);
    let identity = &through["identity"];
    let (start, mut end) = (sequence(after).ok_or_else(cursor_error)?, sequence(through).ok_or_else(cursor_error)?);
    let mut target = through.clone();
    if after["identity"] != *identity || start > end || !identity.is_object() { return Err(cursor_error()); }
    records.retain(|r| record_head(r, admissions)["identity"] == *identity);
    records.sort_by_key(|r| sequence(record_head(r, admissions)));
    let limit = if admissions { 64 } else { 32 };
    let count = args["max_records"].as_u64().unwrap_or(limit).clamp(1, limit) as usize;
    let budget = args["max_encoded_bytes"].as_u64().unwrap_or(262_144).min(262_144) as usize;
    if end > 0 {
        match records.iter().map(|r| record_head(r, admissions)).find(|h| sequence(h) == Some(end)) {
            Some(ret) if cursor_of(ret) != *through => return Err(cursor_error()),
            None if admissions => return Err(cursor_error()),
            // A live text part has one replaceable record. A round trip may
            // take longer than its lifetime. Resolve a missing wake-up against
            // this same owner's snapshot, without chasing another heads read.
            None if args["live"] == true && start < end => {
                let Some(latest) = records.last().map(|r| &r["header"])
                    .filter(|head| sequence(head).is_some_and(|seq| seq > end))
                else { return Ok(json!({"status": "snapshot_required"})); };
                target = cursor_of(latest);
                end = sequence(latest).ok_or_else(cursor_error)?;
            }
            None => return Ok(json!({"status": "snapshot_required"})),
            _ => {}
        }
    }
    let (mut bytes, mut page, mut next) = (2usize, Vec::new(), after.clone());
    for record in records {
        let h = record_head(&record, admissions);
        let seq = sequence(h).ok_or_else(cursor_error)?;
        if seq == start && start > 0 && cursor_of(h) != *after { return Err(cursor_error()); }
        if seq <= start || seq > end { continue; }
        if admissions && seq != start + page.len() as u64 + 1 { return Err(cursor_error()); }
        let size = serde_json::to_vec(&record).map_err(|_| cursor_error())?.len() + usize::from(!page.is_empty());
        if page.len() == count || bytes + size > budget { break; }
        bytes += size;
        next = cursor_of(h);
        page.push(record);
    }
    if page.is_empty() && start != end { return Err(("page_too_small", "record does not fit requested journal page".into())); }
    let mut resp = json!({"after": after, "through": target, "next": next, "complete": next == target, "records": page});
    if target != *through {
        // Never change the end of a paged read. Recovery and terminal reads
        // still use the original exact-cursor protocol.
        if next != target { return Ok(json!({"status":"snapshot_required"})); }
        resp["supersedes"] = through.clone();
    }
    if !admissions { resp["status"] = json!("records"); }
    Ok(resp)
}

pub(super) fn dispatch_read_run_message_admissions(store: &Store, args: &Value) -> JournalResult<Value> {
    let id = &args["through"]["identity"];
    let (conv, run) = (id["conversation_id"].as_str().ok_or_else(cursor_error)?, id["run_id"].as_str().ok_or_else(cursor_error)?);
    let records = store.get_kv(&format!("run_admissions:{conv}:{run}")).storage_err()?.and_then(|v| v.as_array().cloned()).unwrap_or_default();
    read_record_page(args, records, true)
}

pub(super) fn dispatch_run_message_admission_reception_state(store: &Store, args: &Value) -> JournalResult<Value> {
    let through = &args["through"];
    let identity = &through["identity"];
    let (host, conv, run, _) = remote_owner(args, identity)?;
    let end = sequence(through).ok_or_else(cursor_error)?;
    let current = store.get_kv(&format!("received_admission:{host}:{conv}:{run}")).storage_err()?.unwrap_or_else(|| zero_cursor(identity));
    if current["identity"] != *identity || (sequence(&current) == Some(end) && current != *through) { return Err(cursor_error()); }
    Ok(current)
}

pub(super) fn dispatch_receive_run_message_admissions(store: &Store, args: &Value) -> JournalResult<Value> {
    let page = &args["page"];
    let (next, after, through) = (&page["next"], &page["after"], &page["through"]);
    let identity = &next["identity"];
    let (host, conv, run, _) = remote_owner(args, identity)?;
    let (start, end, limit) = (sequence(after).ok_or_else(cursor_error)?, sequence(next).ok_or_else(cursor_error)?, sequence(through).ok_or_else(cursor_error)?);
    let records = page["records"].as_array().ok_or_else(cursor_error)?;
    if after["identity"] != *identity || through["identity"] != *identity || end > limit
        || end.checked_sub(start) != Some(records.len() as u64) || records.len() > 64
        || page["complete"].as_bool() != Some(next == through) || (end == limit && next != through)
        || records.iter().enumerate().any(|(n, r)| r["identity"] != *identity || sequence(r) != Some(start + n as u64 + 1))
        || records.last().is_some_and(|r| cursor_of(r) != *next)
    {
        return Err(cursor_error());
    }
    let (key, binding, owner) = (format!("received_admission:{host}:{conv}:{run}"), format!("received_run_owner:{conv}:{}", json!(run)), json!([host, identity]));
    let accepted = store.with_write_tx(|tx| {
        if tx.get_kv(&binding)?.is_some_and(|v| v != owner) { return Ok(false); }
        let current = tx.get_kv(&key)?.unwrap_or_else(|| zero_cursor(identity));
        if current["identity"] != *identity { return Ok(false); }
        if sequence(&current).unwrap_or(0) >= end { return Ok(current == *next || sequence(&current) > Some(end)); }
        if current != *after { return Ok(false); }
        let source = nola_store::db::ConversationSourceOwner::remote(host, identity["source_store_epoch"].as_str().unwrap_or_default());
        if !tx.bind_conversation_source(conv, &source)? { return Ok(false); }
        tx.set_kv(&binding, &owner)?;
        for r in records {
            if let Some(id) = r["assistant_message_id"].as_str() {
                let mut admitted = identity.clone();
                admitted["assistant_message_id"] = json!(id);
                tx.set_kv(&format!("received_message_owner:{conv}:{}", json!([host, &admitted])), &admitted)?;
            }
        }
        tx.set_kv(&key, next)?;
        Ok(true)
    }).storage_err()?;
    if !accepted { return Err(cursor_error()); }
    Ok(next.clone())
}

pub(super) fn dispatch_local_run_assistant_journal_heads(store: &Store, args: &Value) -> JournalResult<Value> {
    let conv_id = args.req_str(&["conversation_id"], "invalid_argument", "missing 'conversation_id'")?;
    let run_id = args.req_str(&["run_id"], "invalid_argument", "missing 'run_id'")?;
    let after = args["after_message_id"].as_str().unwrap_or("");
    let limit = args["limit"].as_u64().unwrap_or(64).clamp(1, 64) as usize;
    let mut heads = store.get_kv(&format!("journal_heads_by_conv:{conv_id}")).storage_err()?.and_then(|v| v.as_array().cloned()).unwrap_or_default();
    if let Some(old) = store.get_kv(&format!("journal_head:{conv_id}:{run_id}")).storage_err()? {
        if !heads.iter().any(|v| v["identity"] == old["identity"]) { heads.push(old); }
    }
    heads.retain(|v| {
        v.pointer("/identity/conversation_id").and_then(Value::as_str) == Some(conv_id)
            && v.pointer("/identity/run_id").and_then(Value::as_str) == Some(run_id)
            && v.pointer("/identity/assistant_message_id").and_then(Value::as_str).is_some_and(|id| id > after)
    });
    heads.sort_by(|a, b| a.pointer("/identity/assistant_message_id").and_then(Value::as_str).cmp(&b.pointer("/identity/assistant_message_id").and_then(Value::as_str)));
    heads.truncate(limit);
    Ok(Value::Array(heads))
}

pub(super) fn dispatch_local_assistant_journal_head(store: &Store, args: &Value) -> JournalResult<Value> {
    let identity = args.get("identity").ok_or(("invalid_argument", "missing 'identity'".into()))?;
    let (conv_id, run_id) = (identity.str_or(&["conversation_id"], ""), identity.str_or(&["run_id"], ""));
    if let Some(cur) = store.get_kv(&format!("journal_head:{conv_id}:{run_id}")).storage_err()? {
        if cur["identity"] == *identity { return Ok(cur); }
    }
    if let Some(head) = store.get_kv(&format!("journal_heads_by_conv:{conv_id}")).storage_err()?
        .and_then(|v| v.as_array()?.iter().find(|h| h["identity"] == *identity).cloned())
    {
        return Ok(head);
    }
    Ok(zero_cursor(identity))
}

pub(super) fn dispatch_open_assistant_journal_snapshot(args: &Value) -> JournalResult<Value> {
    Ok(json!({"snapshot_id": new_id(), "at": args.get("at").cloned().ok_or(("invalid_argument", "missing 'at'".into()))?}))
}

pub(super) fn dispatch_read_assistant_journal(store: &Store, args: &Value) -> JournalResult<Value> {
    let id = &args["through"]["identity"];
    let (conv, run) = (id["conversation_id"].as_str().ok_or_else(cursor_error)?, id["run_id"].as_str().ok_or_else(cursor_error)?);
    let mut records = store.list_module_records_with_prefix::<Value>("assistant_journal_record", &format!("{conv}:{run}:")).storage_err()?;
    if records.is_empty() {
        records = store.get_kv(&format!("journal_records:{conv}:{run}")).storage_err()?.and_then(|v| v.as_array().cloned()).unwrap_or_default();
    }
    let mut page = read_record_page(args, records, false)?;
    if args["include_inline_chunks"] == true && page["status"] == "records" {
        attach_inline_chunks(store, args, &mut page)?;
    }
    Ok(page)
}

pub(super) fn dispatch_read_assistant_journal_record_chunk(store: &Store, args: &Value) -> JournalResult<Value> {
    let identity = args.pointer("/snapshot/at/identity").or_else(|| args.get("identity"));
    let conv_id = identity.and_then(|i| i["conversation_id"].as_str()).unwrap_or("");
    let run_id = identity.and_then(|i| i["run_id"].as_str()).unwrap_or("");
    let part_id = args.str_or(&["part_id"], "");
    let field = args.pointer("/content/field").and_then(Value::as_str).unwrap_or(part_id);
    let root = args.pointer("/content/content_root").and_then(Value::as_str).ok_or_else(cursor_error)?;
    let want: usize = args.pointer("/content/utf8_bytes").and_then(Value::as_str).and_then(|s| s.parse().ok()).ok_or_else(cursor_error)?;
    if args["chunk_index"] != "0" && args["chunk_index"] != 0 { return Err(cursor_error()); }
    let owner = store.get_module_record::<Value>("assistant_journal_part", &format!("{conv_id}:{run_id}:{part_id}")).storage_err()?;
    if owner.as_ref().and_then(|h| h.get("identity")) != identity || identity.is_none() { return Err(cursor_error()); }
    let stored = match store.get_kv(&format!("assistant_journal_content_by_root:{conv_id}:{run_id}:{part_id}:{field}:{root}")).storage_err()? {
        Some(v) => Some(v),
        None => store.get_kv(&format!("assistant_journal_content:{conv_id}:{run_id}:{part_id}:{field}")).storage_err()?,
    };
    let text = stored.as_ref().and_then(|v| v["text"].as_str()).and_then(|s| s.get(..want)).ok_or_else(cursor_error)?;
    let digest = sha256_hex(text.as_bytes());
    if digest != root { return Err(("snapshot_unavailable", "requested journal bytes are no longer retained".into())); }
    Ok(json!({"digest": digest, "utf8_bytes": text.len().to_string(), "data_base64": BASE64_STANDARD.encode(text.as_bytes())}))
}

// A paired reader can request the same verified chunks with its record page.
// Unmodified clients, large bodies and unavailable historical bytes continue
// to use the snapshot path. This field is never part of a durable journal head.
const INLINE_BODY_BYTES: usize = 32 * 1024;

fn nonempty_bodies(record: &Value) -> impl Iterator<Item = &Value> {
    record["batch"]["head"]["bodies"].as_array().into_iter().flatten()
        .filter(|body| body["utf8_bytes"] != "0")
}

fn inline_chunks(store: &Store, record: &Value, remaining: usize) -> Option<Value> {
    let mut budget = INLINE_BODY_BYTES.min(remaining);
    let mut chunks = Vec::new();
    for body in nonempty_bodies(record) {
        if body["chunk_count"] != "1" { return None; }
        budget = budget.checked_sub(body["utf8_bytes"].as_str()?.parse().ok()?)?;
        chunks.push(dispatch_read_assistant_journal_record_chunk(store, &json!({
            "identity": record["header"]["identity"], "part_id": record["batch"]["part_id"],
            "content": body, "chunk_index": "0"
        })).ok()?);
    }
    (!chunks.is_empty()).then_some(Value::Array(chunks))
}

fn attach_inline_chunks(store: &Store, args: &Value, page: &mut Value) -> JournalResult<()> {
    let limit = args["max_encoded_bytes"].as_u64().unwrap_or(262_144).min(262_144) as usize;
    let used = serde_json::to_vec(&page["records"]).map_err(|_| cursor_error())?.len();
    let mut remaining = limit.saturating_sub(used);
    for record in page["records"].as_array_mut().into_iter().flatten() {
        if remaining == 0 { break; }
        let Some(chunks) = inline_chunks(store, record, remaining) else { continue; };
        let size = br#","inline_chunks":"#.len() + serde_json::to_vec(&chunks).map_err(|_| cursor_error())?.len();
        if size <= remaining {
            record["inline_chunks"] = chunks;
            remaining -= size;
        }
    }
    Ok(())
}

fn remote_owner<'a>(args: &'a Value, identity: &'a Value) -> JournalResult<(&'a str, &'a str, &'a str, &'a str)> {
    let req = |v: Option<&'a str>| v.filter(|s| !s.is_empty()).ok_or_else(cursor_error);
    req(identity["source_store_epoch"].as_str())?;
    Ok((req(args.str_any(&["source_host_id", "sourceHostID"]))?, req(identity["conversation_id"].as_str())?,
        req(identity["run_id"].as_str())?, req(identity["assistant_message_id"].as_str())?))
}

fn valid_admission(get: impl Fn(&str) -> Result<Option<Value>, nola_store::StoreError>, host: &str, identity: &Value) -> Result<bool, nola_store::StoreError> {
    let (conv, run) = (identity["conversation_id"].as_str().unwrap_or(""), identity["run_id"].as_str().unwrap_or(""));
    if get(&format!("received_message_owner:{conv}:{}", json!([host, identity])))?.as_ref() == Some(identity) { return Ok(true); }
    Ok(get(&format!("received_admission:{host}:{conv}:{run}"))?.is_some_and(|v| v["identity"] == *identity && sequence(&v).is_some_and(|s| s > 0)))
}

pub(super) fn reception_cursor(get: impl Fn(&str) -> Result<Option<Value>, nola_store::StoreError>, host: &str, identity: &Value) -> Result<Value, nola_store::StoreError> {
    let key = serde_json::to_string(&(host, identity))?;
    let conv = identity["conversation_id"].as_str().unwrap_or("");
    if let Some(c) = get(&format!("received_journal_owner:{conv}:{key}"))? { return Ok(c); }
    let run = identity["run_id"].as_str().unwrap_or("");
    Ok(get(&format!("received_journal:{host}:{conv}:{run}"))?.filter(|v| v["identity"] == *identity).unwrap_or_else(|| zero_cursor(identity)))
}

fn checked_reception_cursor(store: &Store, host: &str, identity: &Value) -> JournalResult<Value> {
    if !valid_admission(|k| store.get_kv(k), host, identity).storage_err()? { return Err(cursor_error()); }
    reception_cursor(|k| store.get_kv(k), host, identity).storage_err()
}

pub(super) fn dispatch_assistant_journal_reception_state(store: &Store, args: &Value) -> JournalResult<Value> {
    let through = &args["through"];
    let identity = &through["identity"];
    let (host, _, _, _) = remote_owner(args, identity)?;
    let end = sequence(through).ok_or_else(cursor_error)?;
    let current = checked_reception_cursor(store, host, identity)?;
    let start = sequence(&current).ok_or_else(cursor_error)?;
    if start == end && current != *through { return Err(cursor_error()); }
    Ok(json!({"after": current, "complete": start >= end}))
}

pub(super) fn decode_std_base64(input: &str) -> Option<Vec<u8>> {
    let (mut out, mut buf, mut bits) = (Vec::with_capacity(input.len() * 3 / 4), 0u32, 0u8);
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A', b'a'..=b'z' => b - b'a' + 26, b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62, b'/' => 63, b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue, _ => return None,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 { bits -= 8; out.push(((buf >> bits) & 0xff) as u8); }
    }
    Some(out)
}

fn stage_key(host: &str, identity: &Value, part: &str, body: &Value) -> String {
    format!("journal_stage:{}:{}", identity["conversation_id"].as_str().unwrap_or(""), json!([host, identity, part, body["field"], body["content_root"]]))
}

fn verified_chunk_payload(content: &Value, chunk: &Value) -> JournalResult<Value> {
    if content["chunk_count"] != "1" { return Err(cursor_error()); }
    let bytes = decode_std_base64(chunk["data_base64"].as_str().ok_or_else(cursor_error)?).ok_or_else(cursor_error)?;
    let (digest, length) = (sha256_hex(&bytes), bytes.len());
    if content["utf8_bytes"] != length.to_string() || chunk["utf8_bytes"] != content["utf8_bytes"]
        || content["content_root"] != digest || chunk["digest"] != digest
    {
        return Err(cursor_error());
    }
    let text = String::from_utf8(bytes).map_err(|_| cursor_error())?;
    Ok(json!({"text": text, "sha256": digest, "total_utf8_bytes": length}))
}

fn verified_inline_payloads(record: &Value) -> JournalResult<Vec<Value>> {
    let Some(chunks) = record.get("inline_chunks") else { return Ok(Vec::new()); };
    let chunks = chunks.as_array().filter(|items| !items.is_empty()).ok_or_else(cursor_error)?;
    if chunks.len() != nonempty_bodies(record).count() { return Err(cursor_error()); }
    let mut budget = INLINE_BODY_BYTES;
    nonempty_bodies(record).zip(chunks).map(|(body, chunk)| {
        let length: usize = body["utf8_bytes"].as_str().and_then(|s| s.parse().ok()).ok_or_else(cursor_error)?;
        budget = budget.checked_sub(length).ok_or_else(cursor_error)?;
        if chunk["data_base64"].as_str().is_none_or(|data| data.len() != length.div_ceil(3) * 4) {
            return Err(cursor_error());
        }
        verified_chunk_payload(body, chunk)
    }).collect()
}

pub(super) fn stage_remote_journal_content(store: &Store, input: &Value) -> JournalResult<Value> {
    let record = &input["record"];
    let identity = &record["header"]["identity"];
    let (host, _, _, _) = remote_owner(input, identity)?;
    let part = input["part_id"].as_str().ok_or_else(cursor_error)?;
    let content = &input["content"];
    if record.pointer("/batch/head/identity") != Some(identity) || record["batch"]["part_id"] != part
        || !record["batch"]["head"]["bodies"].as_array().is_some_and(|refs| refs.contains(content))
        || input.pointer("/expected_prefix/chunk_count").and_then(Value::as_str) != Some("0")
        || content["chunk_count"] != "1"
    {
        return Err(cursor_error());
    }
    let chunk = &input["chunks"].as_array().filter(|v| v.len() == 1).ok_or_else(cursor_error)?[0];
    let payload = verified_chunk_payload(content, chunk)?;
    let seq = sequence(&record["header"]).ok_or_else(cursor_error)?;
    let ok = store.with_write_tx(|tx| {
        if !valid_admission(|k| tx.get_kv(k), host, identity)? { return Ok(false); }
        if sequence(&reception_cursor(|k| tx.get_kv(k), host, identity)?) < Some(seq) {
            tx.set_kv(&stage_key(host, identity, part, content), &payload)?;
        }
        Ok(true)
    }).storage_err()?;
    if !ok { return Err(cursor_error()); }
    Ok(content.clone())
}

pub(super) fn dispatch_next_assistant_journal_content(store: &Store, args: &Value) -> JournalResult<Value> {
    let record = args.get("record").unwrap_or(&Value::Null);
    let identity = record.pointer("/header/identity").unwrap_or(&Value::Null);
    let (conv_id, run_id) = (identity.str_or(&["conversation_id"], ""), identity.str_or(&["run_id"], ""));
    let (host, _, _, _) = remote_owner(args, identity)?;
    let seq = sequence(&record["header"]).ok_or_else(cursor_error)?;
    if sequence(&checked_reception_cursor(store, host, identity)?) >= Some(seq) { return Ok(Value::Null); }
    // The receiver verifies every inline body before atomically admitting the record.
    if record.get("inline_chunks").is_some() { return Ok(Value::Null); }
    let Some(head) = record.pointer("/batch/head") else { return Ok(Value::Null); };
    let part_id = head.str_or(&["part_id"], "");
    if part_id.is_empty() || conv_id.is_empty() || run_id.is_empty() { return Ok(Value::Null); }
    for body in head.arr_any(&["bodies"]).into_iter().flatten() {
        let field = body.str_any(&["field"]).unwrap_or(part_id);
        let target_bytes = body.get("utf8_bytes").and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64())).unwrap_or(0);
        if target_bytes == 0 { continue; }
        let staged = store.get_kv(&format!("assistant_journal_content:{conv_id}:{run_id}:{part_id}:{field}")).storage_err()?;
        let complete = staged.as_ref().is_some_and(|v| v["sha256"] == body["content_root"] && v["total_utf8_bytes"].as_u64() == Some(target_bytes));
        if !complete && store.get_kv(&stage_key(host, identity, part_id, body)).storage_err()?.is_none() {
            return Ok(json!({
                "part_id": part_id, "content": body,
                "expected_prefix": {
                    "field": field, "content_generation": body.str_or(&["content_generation"], "1"),
                    "utf8_bytes": "0", "chunk_count": "0", "content_root": "0".repeat(64)
                }
            }));
        }
    }
    Ok(Value::Null)
}

pub(super) fn dispatch_receive_assistant_journal_record(store: &Store, args: &Value) -> JournalResult<Value> {
    let record = &args["record"];
    let (header, head) = (&record["header"], &record["batch"]["head"]);
    let identity = &header["identity"];
    let (host, conv, run, assistant) = remote_owner(args, identity)?;
    let part = head["part_id"].as_str().filter(|s| !s.is_empty()).ok_or_else(cursor_error)?;
    if head["identity"] != *identity || record["batch"]["part_id"] != part { return Err(cursor_error()); }
    let seq = sequence(header).filter(|s| *s > 0).ok_or_else(cursor_error)?;
    let cursor = cursor_of(header);
    let batch = sha256_hex(canonical_json_value(head).to_string().as_bytes());
    let prev = header["previous_record_digest"].as_str().ok_or_else(cursor_error)?;
    if header["operation_batch_digest"] != batch || header["record_digest"] != sha256_hex(format!("{prev}:{seq}:{batch}").as_bytes()) {
        return Err(cursor_error());
    }
    let mut inline = verified_inline_payloads(record)?.into_iter();
    let applied = store.with_write_tx(|tx| {
        if !valid_admission(|k| tx.get_kv(k), host, identity)? { return Ok(None); }
        let current = reception_cursor(|k| tx.get_kv(k), host, identity)?;
        let pos = sequence(&current).unwrap_or(0);
        if pos >= seq { return Ok((pos > seq || cursor == current).then_some(false)); }
        if seq == pos + 1 && current["record_digest"] != prev { return Ok(None); }
        let part_key = format!("{conv}:{run}:{assistant}:{part}");
        if tx.get_module_record::<Value>("assistant_journal_part", &part_key)?.is_some_and(|p| p["identity"] != *identity) {
            return Ok(None);
        }
        let mut bodies = Vec::new();
        for body in head["bodies"].as_array().into_iter().flatten() {
            let Some(field) = body["field"].as_str() else { return Ok(None); };
            let key = format!("assistant_journal_content:{conv}:{run}:{part}:{field}");
            let staging = stage_key(host, identity, part, body);
            let payload = if body["utf8_bytes"] == "0" {
                if body["content_root"] != sha256_hex(b"") { return Ok(None); }
                json!({"text": "", "sha256": body["content_root"], "total_utf8_bytes": 0})
            } else if let Some(payload) = inline.next() { payload }
            else if let Some(staged) = tx.get_kv(&staging)? { staged }
            else if let Some(existing) = tx.get_kv(&key)?.filter(|v| v["sha256"] == body["content_root"]) { existing }
            else { return Ok(None); };
            bodies.push((key, staging, payload));
        }
        for (key, staging, payload) in bodies { tx.set_kv(&key, &payload)?; tx.delete_kv(&staging)?; }
        tx.put_module_record("assistant_journal_part", &part_key, head)?;
        let key = serde_json::to_string(&(host, identity))?;
        tx.set_kv(&format!("received_journal_owner:{conv}:{key}"), &cursor)?;
        tx.set_kv(&format!("journal_head:{conv}:{run}"), &cursor)?;
        let heads_key = format!("journal_heads_by_conv:{conv}");
        let mut heads = tx.get_kv(&heads_key)?.and_then(|v| v.as_array().cloned()).unwrap_or_default();
        heads.retain(|h| h["identity"] != *identity);
        heads.push(cursor.clone());
        tx.set_kv(&heads_key, &json!(heads))?;
        Ok(Some(true))
    }).storage_err()?.ok_or_else(cursor_error)?;
    Ok(json!({"applied": applied, "cursor": cursor}))
}

pub(super) fn dispatch_local_assistant_run_terminal_seal(store: &Store, args: &Value) -> JournalResult<Value> {
    let conv_id = args.req_str(&["conversation_id"], "invalid_argument", "missing 'conversation_id'")?;
    let run_id = args.req_str(&["run_id"], "invalid_argument", "missing 'run_id'")?;
    let Some(mut seal) = store.get_kv(&format!("run_terminal_seal:{conv_id}:{run_id}")).storage_err()? else {
        return Ok(Value::Null);
    };
    if seal["identity"]["conversation_id"] != conv_id || seal["identity"]["run_id"] != run_id {
        return Err(cursor_error());
    }
    // One paired read for the common single-page run. Use the same readers,
    // including the durable seal comparison, as resumed / paginated requests.
    // Only decorate the wire copy, never the seal stored or sent for admission.
    if args["include_terminal_page"] == true {
        let manifest = dispatch_read_local_assistant_run_terminal_manifest(store, &json!({"seal":seal}))?;
        let context = local_context_usage_record(store, &seal["identity"])?;
        let page = json!({"manifest":manifest, "context_usage":context});
        let limit = args["max_encoded_bytes"].as_u64().unwrap_or(131_072).min(131_072) as usize;
        seal["terminal_page"] = page;
        if serde_json::to_vec(&seal).map_err(|_| cursor_error())?.len() > limit {
            seal.as_object_mut().ok_or_else(cursor_error)?.remove("terminal_page");
        }
    }
    Ok(seal)
}

pub(super) fn dispatch_read_local_assistant_run_terminal_manifest(store: &Store, args: &Value) -> JournalResult<Value> {
    let seal = args.get("seal").cloned().ok_or(("invalid_argument", "missing 'seal'".into()))?;
    let conv_id = seal.ptr_str(&["/identity/conversation_id"]).ok_or_else(cursor_error)?;
    let run_id = seal.ptr_str(&["/identity/run_id"]).ok_or_else(cursor_error)?;
    let start = match args.get("after_entry") {
        None => 0,
        Some(Value::String(s)) => s.parse::<usize>().ok().filter(|n| n.to_string() == *s).ok_or_else(cursor_error)?,
        Some(v) => v.as_u64().and_then(|n| usize::try_from(n).ok()).ok_or_else(cursor_error)?,
    };
    let limit = args.u64_any(&["max_entries", "limit"]).unwrap_or(64).clamp(1,64) as usize;
    store.with_read_snapshot(|view| {
        let saved = view.get_kv(&format!("run_terminal_seal:{conv_id}:{run_id}"))?;
        let record = view.get_kv(&format!("run_terminal_manifest:{conv_id}:{run_id}"))?;
        let Some(entries) = record.as_ref().and_then(Value::as_array) else { return Ok(None); };
        if saved.as_ref() != Some(&seal) || start > entries.len() || seal["entry_count"] != entries.len().to_string() {
            return Ok(None);
        }
        let end = start.saturating_add(limit).min(entries.len());
        Ok(Some(json!({
            "seal":seal, "after_entry":start.to_string(), "next_entry":end.to_string(),
            "complete":end == entries.len(), "entries":&entries[start..end]
        })))
    }).storage_err()?.ok_or_else(cursor_error)
}
