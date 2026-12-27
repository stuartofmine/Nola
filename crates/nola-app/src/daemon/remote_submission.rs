// SPDX-License-Identifier: AGPL-3.0-only
//! Client-side paired submissions. The receipt must match the frozen request and
//! its admission before the conversation can acquire a remote source.
use super::canonical_json_value;
use crate::json_args::{pick_str, pick_val, JsonValueExt, StorageErrExt};
use nola_store::{db::ConversationSourceOwner, Store, StoreError, StoreTx};
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};

type CommandResult<T> = Result<T, (&'static str, String)>;

fn conflict() -> StoreError {
    StoreError::Conflict("submission_conflict".into())
}

fn write(store: &Store, op: impl FnOnce(&StoreTx<'_>) -> Result<Value, StoreError>) -> CommandResult<Value> {
    store.with_write_tx(op).map_err(|e| match e {
        StoreError::Conflict(_) => ("submission_conflict", e.to_string()),
        _ => ("storage_error", e.to_string()),
    })
}

fn identity_keys(identity: &Value) -> CommandResult<(&str, &str)> {
    if [
        "source_host_id",
        "client_id",
        "conversation_id",
        "submission_id",
        "user_message_id",
        "assistant_message_id",
    ]
    .iter()
    .any(|field| identity[*field].as_str().is_none_or(|s| s.trim().is_empty()))
        || identity["assistant_message_id"] == identity["user_message_id"]
    {
        return Err(("invalid_argument", "submission_identity_mismatch".into()));
    }
    Ok((
        identity["conversation_id"].as_str().unwrap(),
        identity["submission_id"].as_str().unwrap(),
    ))
}

fn valid_digest(d: &str) -> bool {
    d.len() == 64 && d.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn request_matches(id: &Value, request: &Value) -> bool {
    request.is_object()
        && request.get("request_digest").is_none()
        && [
            ("expected_host_id", "source_host_id"),
            ("client_id", "client_id"),
            ("conversationId", "conversation_id"),
            ("conversation_id", "conversation_id"),
            ("submission_id", "submission_id"),
            ("assistant_message_id", "assistant_message_id"),
            ("user_message_id", "user_message_id"),
        ]
        .iter()
        .all(|(field, key)| request.get(*field).is_none_or(|v| v == &id[*key]))
}

fn update_active(tx: &StoreTx<'_>, id: &Value, digest: &Value, observed: bool) -> Result<(), StoreError> {
    let conv = id["conversation_id"].as_str().ok_or_else(conflict)?;
    let run = id["submission_id"].as_str().ok_or_else(conflict)?;
    let key = format!("current_run:{conv}");
    if let Some(active) = tx.get_kv(&key)?.filter(|v| !v.is_null()) {
        if active["run_id"] != run
            || active["source_host_id"] != id["source_host_id"]
            || active["assistant_message_id"] != id["assistant_message_id"]
        {
            return Err(conflict());
        }
        return Ok(());
    }
    if tx
        .get_kv(&format!("run_terminal_seal:{conv}:{run}"))?
        .is_some_and(|s| s["identity"]["conversation_id"] == conv && s["identity"]["run_id"] == run)
    {
        return Ok(());
    }
    let mut active = json!({
        "conversation_id": conv, "run_id": run, "kind": if observed { "remote" } else { "conversation" },
        "assistant_message_id": id["assistant_message_id"], "source_host_id": id["source_host_id"],
        "next_event_sequence": 1, "status": "running", "updated_at_ms": now_ms()
    });
    active[if observed {
        "invocation_config_digest"
    } else {
        "request_digest"
    }] = digest.clone();
    tx.set_kv(&key, &active)
}

fn clear_if_current(tx: &StoreTx<'_>, conv: &str, id: &Value) -> Result<(), StoreError> {
    let key = format!("current_run:{conv}");
    if tx.get_kv(&key)?.is_some_and(|run| {
        run["run_id"] == id["submission_id"]
            && run["source_host_id"] == id["source_host_id"]
            && run["assistant_message_id"] == id["assistant_message_id"]
    }) {
        tx.delete_kv(&key)?;
    }
    Ok(())
}

// A queued draft is provisional until the source confirms that the same
// item was still at the head. Keep it within the existing intent transaction,
// out of both the public intent and the conversation projection.
fn public_intent(mut intent: Value) -> Value {
    if let Some(map) = intent.as_object_mut() { map.remove("pending_queue"); }
    intent
}

fn admit_user(
    tx: &StoreTx<'_>, identity: &Value, input: &Value, created_at_ms: &Value,
) -> Result<(), StoreError> {
    let conv_id = identity["conversation_id"].as_str().ok_or_else(conflict)?;
    let user_message_id = identity["user_message_id"].as_str().ok_or_else(conflict)?;
    let sub_id = identity["submission_id"].as_str().ok_or_else(conflict)?;
    if let Some(text) = input["user_text"].as_str() {
        let admission = format!("msg_admission:{conv_id}:{user_message_id}");
        if tx.get_kv(&admission)?.is_none() {
            let metadata = input["user_content_json"]
                .as_str()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .unwrap_or_default();
            let attachments = metadata["nola.attachments"]
                .as_str()
                .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
                .and_then(|payload| payload.get("items").cloned())
                .unwrap_or_else(|| json!([]));
            let event = tx.append_event(
                conv_id,
                "user_message",
                json!({
                    "id": user_message_id, "message_id": user_message_id,
                    "run_id": sub_id, "role": "user",
                    "content": metadata["displayText"].as_str().unwrap_or(text),
                    "attachments": attachments, "created_at_ms": created_at_ms
                }),
                50_000,
            )?;
            tx.set_kv(&admission, &json!({
                    "ok": true, "admitted": true, "conversation_id": conv_id,
                    "message_id": user_message_id, "seq": event.seq, "created_at_ms": created_at_ms
                }))?;
        }
    }
    Ok(())
}

fn bind(store: &Store, identity: &Value, request: &Value) -> CommandResult<Value> {
    let (conv, run) = identity_keys(identity)?;
    if !request_matches(identity, request) {
        return Err(("invalid_argument", "submission_identity_mismatch".into()));
    }
    let digest = sha256_hex(canonical_json_value(request).to_string().as_bytes());
    write(store, |tx| {
        let key = format!("remote_sub_intent:{conv}");
        let previous = tx.get_kv(&key)?.ok_or_else(conflict)?;
        if previous["identity"] != *identity
            || !tx
                .snapshot()
                .conversation_source_owner(conv)?
                .allows_host(identity["source_host_id"].as_str().unwrap_or_default())
        {
            return Err(conflict());
        }
        if previous["phase"] != "prepared" {
            return if previous["request_digest"] == digest {
                Ok(public_intent(previous))
            } else {
                Err(conflict())
            };
        }
        let request_key = format!("remote_sub_req:{conv}:{run}");
        if tx.get_kv(&request_key)?.is_some_and(|v| v != *request) {
            return Err(conflict());
        }
        let mut intent = json!({"identity":identity, "request_digest":digest, "phase":"bound"});
        if let Some(pending) = previous.get("pending_queue") {
            if pending["queued_message_id"] != request["queued_message_id"]
                || pending["user_text"] != crate::turn_context::chat_request_text(request)
            {
                return Err(conflict());
            }
            intent["pending_queue"] = pending.clone();
        }
        update_active(tx, identity, &intent["request_digest"], false)?;
        tx.set_kv(&request_key, request)?;
        tx.set_kv(&format!("remote_sub_req_digest:{conv}:{digest}"), request)?;
        tx.set_kv(&key, &intent)?;
        Ok(public_intent(intent))
    })
}

fn read_request(store: &Store, input: &Value, args: &Value) -> CommandResult<Value> {
    let identity = pick_val(&[input, args], &["identity"]);
    let conv = identity
        .and_then(|i| i.str_non_empty(&["conversation_id"]))
        .or_else(|| input.str_non_empty(&["conversation_id"]))
        .ok_or(("invalid_argument", "missing conversation_id".into()))?;
    let digest = pick_str(&[input, args], &["request_digest"]);
    let run = identity
        .and_then(|i| i.str_non_empty(&["submission_id"]))
        .unwrap_or("default");
    store
        .with_read_snapshot(|view| {
            if let Some(id) = identity {
                let intent = view.get_kv(&format!("remote_sub_intent:{conv}"))?;
                let record = if intent.as_ref().is_some_and(|v| v["identity"] == *id) {
                    intent
                } else {
                    view.get_kv(&format!("remote_sub_receipt:{conv}:{run}"))?
                };
                if record.is_none_or(|r| r["identity"] != *id || digest.is_some_and(|d| r["request_digest"] != d)) {
                    return Ok(Value::Null);
                }
            }
            let request = if let Some(d) = digest {
                if !valid_digest(d) {
                    return Ok(Value::Null);
                }
                view.get_kv(&format!("remote_sub_req_digest:{conv}:{d}"))?
            } else {
                None
            };
            let request = match request {
                Some(v) => v,
                None => view
                    .get_kv(&format!("remote_sub_req:{conv}:{run}"))?
                    .unwrap_or(Value::Null),
            };
            if request.is_null()
                || identity.is_some_and(|i| !request_matches(i, &request))
                || digest.is_some_and(|d| sha256_hex(canonical_json_value(&request).to_string().as_bytes()) != d)
            {
                return Ok(Value::Null);
            }
            Ok(request)
        })
        .storage_err()
}

fn receive(store: &Store, receipt: &Value, observe: bool) -> CommandResult<Value> {
    let id = &receipt["identity"];
    let (conv, run) = identity_keys(id)?;
    let phase = receipt["phase"].as_str().unwrap_or_default();
    let digest = &receipt["request_digest"];
    if receipt["protocol_version"] != 1
        || digest.as_str().is_none_or(|d| !valid_digest(d))
        || !matches!(phase, "admitted" | "cancelled" | "rejected" | "prepared")
        || (phase == "admitted") != !receipt["admission"].is_null()
        || (observe && phase != "admitted")
    {
        return Err(("invalid_argument", "invalid_submission_request".into()));
    }
    write(store, |tx| {
        let intent_key = format!("remote_sub_intent:{conv}");
        let previous = tx.get_kv(&intent_key)?.unwrap_or(Value::Null);
        let host = id["source_host_id"].as_str().ok_or_else(conflict)?;
        if observe {
            if matches!(previous["phase"].as_str(), Some("prepared" | "bound")) && previous["identity"] != *id {
                return Err(conflict());
            }
        } else if previous["identity"] != *id
            || previous["request_digest"] != *digest
            || (previous["phase"] != "bound" && previous["phase"] != phase)
        {
            return Err(conflict());
        }

        // A repeated observation is safe. Neither stale deliveries nor callbacks
        // from an earlier client may replace the admitted identity or digest.
        for ns in ["remote_sub_receipt", "observed_remote_run"] {
            if let Some(saved) = tx.get_kv(&format!("{ns}:{conv}:{run}"))? {
                if saved["identity"] != *id
                    || saved["request_digest"] != *digest
                    || (saved["phase"] != "prepared"
                        && (saved["phase"] != phase || saved["admission"] != receipt["admission"]))
                {
                    return Err(conflict());
                }
            }
        }
        if phase == "admitted" {
            let source = ConversationSourceOwner::from_admission(receipt);
            if !tx.bind_conversation_source(conv, &source)? {
                return Err(conflict());
            }
            if let Some(pending) = previous.get("pending_queue") {
                if previous["identity"] != *id || previous["request_digest"] != *digest || previous["phase"] != "bound" {
                    return Err(conflict());
                }
                admit_user(tx, id, pending, &pending["created_at_ms"])?;
            }
        } else if !tx.snapshot().conversation_source_owner(conv)?.allows_host(host) {
            return Err(conflict());
        }
        if observe {
            update_active(tx, id, digest, true)?;
            tx.set_kv(&format!("observed_remote_run:{conv}:{run}"), receipt)?;
            return Ok(json!({"ok":true, "adopted":true, "receipt":receipt}));
        }
        if matches!(phase, "cancelled" | "rejected") {
            clear_if_current(tx, conv, id)?;
        }
        // The source can acknowledge a prepared request while the client already
        // has the bound request. Keep the digest attached to the bound phase.
        let intent = if phase == "prepared" {
            previous.clone()
        } else {
            json!({"identity":id, "request_digest":digest, "phase":phase})
        };
        let key = format!("remote_sub_receipt:{conv}:{run}");
        if tx.get_kv(&key)?.as_ref() != Some(receipt) {
            tx.set_kv(&key, receipt)?;
        }
        if previous != intent {
            tx.set_kv(&intent_key, &intent)?;
        }
        Ok(public_intent(intent))
    })
}

fn abandon(store: &Store, id: &Value) -> CommandResult<Value> {
    let (conv, _) = identity_keys(id)?;
    write(store, |tx| {
        let key = format!("remote_sub_intent:{conv}");
        let current = tx.get_kv(&key)?.ok_or_else(conflict)?;
        if current["identity"] != *id || !matches!(current["phase"].as_str(), Some("prepared" | "bound")) {
            return Err(conflict());
        }
        clear_if_current(tx, conv, id)?;
        tx.delete_kv(&key)?;
        Ok(json!({"identity":id, "request_digest": current["request_digest"], "phase":"cancelled"}))
    })
}

/// Retaining a receipt is necessary for replay. A terminal receipt is
/// not an unresolved submission, even if it was originally admitted.
pub(super) fn pending_for_recovery(
    store: &Store, owner: &str, expected_run: &str,
) -> std::result::Result<Value, nola_store::StoreError> {
    store.with_read_snapshot(|view| {
        let Some(intent) = view.get_kv(&format!("remote_sub_intent:{owner}"))? else {
            return Ok(Value::Null);
        };
        let identity = &intent["identity"];
        let run = identity["submission_id"].as_str().unwrap_or("");
        if identity["conversation_id"] != owner || run.is_empty()
            || (!expected_run.is_empty() && expected_run != run)
        {
            return Ok(Value::Null);
        }
        match intent["phase"].as_str() {
            Some("prepared" | "bound") => Ok(public_intent(intent)),
            Some("admitted") => {
                let terminal = view.get_kv(&format!("run_terminal_seal:{owner}:{run}"))?;
                if terminal.is_some_and(|seal| {
                    seal["identity"]["conversation_id"] == owner && seal["identity"]["run_id"] == run
                        && seal["identity"]["assistant_message_id"] == identity["assistant_message_id"]
                }) {
                    Ok(Value::Null)
                } else {
                    Ok(public_intent(intent))
                }
            }
            _ => Ok(Value::Null),
        }
    })
}

pub(super) fn dispatch(store: &Store, cmd: &str, args: &Value) -> CommandResult<Value> {
    let input = args.get("input").unwrap_or(args);
    let field = |k: &str| {
        input
            .get(k)
            .or_else(|| args.get(k))
            .ok_or(("invalid_argument", format!("missing '{k}'")))
    };
    match cmd {
        "load_conversation_source_owner" => {
            let conv = args.req_str(
                &["conversation_id", "id"],
                "invalid_argument",
                "missing conversation_id",
            )?;
            store
                .with_read_snapshot(|view| {
                    let session = crate::runtime_state::session_in_snapshot(view, conv)?;
                    let owner = view.conversation_source_owner(session.as_ref().map_or(conv, |s| s.id.as_str()))?;
                    Ok(serde_json::to_value(owner)?)
                })
                .storage_err()
        }
        "read_remote_submission_intent" => {
            let conv = args.req_str(
                &["conversation_id", "id"],
                "invalid_argument",
                "missing conversation_id",
            )?;
            Ok(store
                .get_kv(&format!("remote_sub_intent:{conv}"))
                .storage_err()?
                .map(public_intent)
                .unwrap_or(Value::Null))
        }
        "bind_remote_submission_request" => bind(store, field("identity")?, field("request")?),
        "read_remote_submission_request" => read_request(store, input, args),
        "accept_remote_submission_receipt" => receive(store, field("receipt")?, false),
        "adopt_observed_remote_run" => receive(store, field("receipt")?, true),
        "abandon_prepared_remote_submission" => abandon(store, field("identity")?),
        "prepare_remote_submission" => {
            let conv_id = pick_str(&[input, args], &["conversation_id"])
                .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let sub_id = input
                .str_any(&["submission_id"])
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(new_id);
            let source_host_id = input.str_or(&["source_host_id"], "local-host");
            let client_id = input.str_or(&["client_id"], "local-client");
            let user_message_id = input.str_any(&["user_message_id"]).unwrap_or(&sub_id);
            let assistant_message_id = input
                .str_any(&["assistant_message_id"])
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{sub_id}:assistant"));
            let identity = json!({
                "source_host_id": source_host_id, "client_id": client_id, "conversation_id": conv_id, "submission_id": sub_id,
                "user_message_id": user_message_id, "assistant_message_id": assistant_message_id
            });
            let mut intent = json!({
                "identity": identity, "request_digest": Value::Null, "phase": "prepared",
                "created_at_ms": input.i64_any(&["created_at_ms"]).unwrap_or_else(now_ms)
            });
            identity_keys(&identity)?;
            let queued_id = input.get("queued_message_id").filter(|id| !id.is_null());
            if let Some(item_id) = queued_id {
                if item_id.as_str().is_none_or(|s| s.trim().is_empty())
                    || input["user_text"].as_str().is_none_or(|s| s.trim().is_empty())
                {
                    return Err(("invalid_argument", "invalid_submission_request".into()));
                }
                intent["pending_queue"] = json!({
                    "queued_message_id": item_id, "user_text": input["user_text"],
                    "user_content_json": input["user_content_json"], "created_at_ms": intent["created_at_ms"]
                });
            }
            write(store, |tx| {
                if !tx
                    .snapshot()
                    .conversation_source_owner(conv_id)?
                    .allows_host(source_host_id)
                {
                    return Err(conflict());
                }
                let intent_key = format!("remote_sub_intent:{conv_id}");
                if let Some(existing) = tx.get_kv(&intent_key)? {
                    if existing["identity"] == identity {
                        if matches!(existing["phase"].as_str(), Some("prepared" | "bound"))
                            && (existing["pending_queue"]["queued_message_id"] != intent["pending_queue"]["queued_message_id"]
                                || existing["pending_queue"]["user_text"] != intent["pending_queue"]["user_text"])
                        {
                            return Err(conflict());
                        }
                        return Ok(public_intent(existing));
                    }
                    if matches!(existing["phase"].as_str(), Some("prepared" | "bound")) {
                        return Err(conflict());
                    }
                }
                if tx.get_kv(&format!("remote_sub_receipt:{conv_id}:{sub_id}"))?.is_some() {
                    return Err(conflict());
                }
                if queued_id.is_none() {
                    admit_user(tx, &identity, input, &intent["created_at_ms"])?;
                }
                tx.set_kv(&intent_key, &intent)?;
                Ok(public_intent(intent))
            })
        }
        _ => unreachable!("remote submission dispatch"),
    }
}
