// SPDX-License-Identifier: AGPL-3.0-only
//! Projection event log/snapshots, part derivation, terminal reception, agent command queue, and task controls.

use crate::json_args::{JsonValueExt, StorageErrExt};
use std::sync::{Condvar, Mutex, OnceLock};

use chrono::Utc;
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::{new_id, now_ms};
use serde_json::{json, Value};

use super::context::build_conversation_projection_response;
use super::get_session_case_insensitive;

pub(super) fn projection_event_scope_key(scope_type: &str, conv_id: Option<&str>) -> String {
    match (scope_type, conv_id) {
        ("conversation", Some(cid)) if !cid.trim().is_empty() => {
            Store::conversation_projection_scope(cid)
        }
        _ => "__proj__:__conversations__".to_string(),
    }
}

static PROJECTION_EPOCH: OnceLock<(Mutex<u64>, Condvar)> = OnceLock::new();

fn projection_notifier() -> &'static (Mutex<u64>, Condvar) {
    PROJECTION_EPOCH.get_or_init(|| (Mutex::new(0), Condvar::new()))
}

pub(super) fn notify_projection_waiters() {
    let (lock, cvar) = projection_notifier();
    let mut epoch = lock.lock().unwrap_or_else(|e| e.into_inner());
    *epoch = epoch.wrapping_add(1);
    cvar.notify_all();
}

fn projection_epoch() -> u64 {
    let (lock, _) = projection_notifier();
    *lock.lock().unwrap_or_else(|e| e.into_inner())
}

fn wait_for_projection_change(observed_epoch: u64, deadline: std::time::Instant) {
    let now = std::time::Instant::now();
    if now >= deadline {
        return;
    }
    // Same-process writes wake immediately via Condvar; cross-process WAL
    // writes are still observed within 50ms without 15ms busy-polling.
    let timeout = deadline
        .saturating_duration_since(now)
        .min(std::time::Duration::from_millis(50));
    let (lock, cvar) = projection_notifier();
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *guard == observed_epoch {
        let _ = cvar.wait_timeout(guard, timeout);
    }
}

pub(super) fn projection_event(conv_id: &str, mutation: Value) -> Value {
    json!({
        "event_id": new_id(),
        "conversation_id": conv_id,
        "mutation": mutation,
        "occurred_at": Utc::now().to_rfc3339()
    })
}

pub(crate) fn append_projection_event(store: &Store, conv_id: &str, mutation: Value) {
    let scope_key = Store::conversation_projection_scope(conv_id);
    let _ = store.append_event(&scope_key, "projection", projection_event(conv_id, mutation), 50_000);
    notify_projection_waiters();
}

pub(super) fn latest_projection_sequence(store: &Store, scope_key: &str) -> u64 {
    store.latest_event_sequence(scope_key).unwrap_or(0).max(0) as u64
}

pub(super) fn dispatch_projection_snapshot(
    store: &Store,
    suite: &ModulesSuite,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let scope = args.get("scope");
    let scope_type = scope
        .and_then(|s| s.get("type"))
        .and_then(|v| v.as_str())
        .unwrap_or("conversations");
    let scope_conv_id = scope
        .and_then(|s| s.get("conversation_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty());

    if scope_type == "conversation" {
        let cid = scope_conv_id.ok_or((
            "invalid_argument",
            "projection_snapshot conversation scope missing 'conversation_id'".into(),
        ))?;
        let Some(sess) = get_session_case_insensitive(store, cid)
            .storage_err()?
        else {
            return Err(("not_found", format!("conversation '{cid}' not found")));
        };
        let page_offset = args
            .pointer("/page/offset")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as usize;
        let page_limit = args
            .pointer("/page/limit")
            .and_then(|v| v.as_u64())
            .unwrap_or(64)
            .clamp(1, 500) as usize;
        let full = build_conversation_projection_response(
            store,
            &sess,
            page_offset,
            Some(page_limit),
            None,
            true,
        );
        let rev = full.u64_any(&["revision"])
            .unwrap_or(1)
            .max(1);
        let has_more = full.bool_any(&["has_more"])
            .unwrap_or(false);
        let seq = full.u64_any(&["event_sequence"]).unwrap_or_else(|| {
            let scope_key = projection_event_scope_key("conversation", Some(&sess.id));
            latest_projection_sequence(store, &scope_key)
                .saturating_add(latest_projection_sequence(store, &sess.id))
        });
        let payload = full.get("projection").cloned().unwrap_or(full);
        return Ok(json!({
            "revision": rev,
            "cursor": {
                "scope": {
                    "type": "conversation",
                    "conversation_id": sess.id
                },
                "sequence": seq
            },
            "records": [{
                "entity_type": "conversation_projection",
                "entity_id": sess.id,
                "revision": rev,
                "payload": payload
            }],
            "page": {
                "offset": page_offset as u64,
                "limit": page_limit,
                "has_more": has_more
            }
        }));
    }

    // Use the same directory predicate before LIMIT as list_conversations.
    // A busy scheduler must not crowd ordinary chats out of the projection.
    let sessions = if scope_type == "root_conversations" {
        store.list_root_directory(200)
    } else {
        store.conversation_page(200, 0, true, false)
    }
    .storage_err()?;
    let conversations: Vec<Value> = crate::web_api::sessions_to_conversation_json(store, &sessions);
    let records: Vec<Value> = sessions
        .iter()
        .zip(conversations.iter())
        .map(|(s, c)| {
            let rev = c.u64_any(&["revision"])
                .unwrap_or(1)
                .max(1);
            let msg_count = c.i64_any(&["messageCount", "message_count"])
                .unwrap_or(0);
            let preview = c
                .str_any(&["preview", "lastMessagePreview", "last_message_preview"])
                .map(|raw| nola_types::strip_markdown_preview(raw, 160))
                .unwrap_or_default();
            json!({
                "entity_type": "conversation_summary",
                "entity_id": s.id,
                "revision": rev,
                "payload": {
                    "id": s.id,
                    "title": s.title,
                    "preview": preview,
                    "workspace_root": s.workspace_root,
                    "workspace_display_name": c.get("workspace_display_name").cloned().unwrap_or(Value::Null),
                    "is_auto_archived": c.get("is_auto_archived").cloned().unwrap_or(json!(false)),
                    "isPinned": c["isPinned"], "isArchived": c["isArchived"], "idleSinceMs": c["idleSinceMs"],
                    "configurationRevision": c["configurationRevision"],
                    "last_user_message_at_ms": c.get("last_user_message_at_ms").cloned().unwrap_or(Value::Null),
                    "revision": rev as i64,
                    "message_count": msg_count,
                    "created_at_ms": s.created_at_ms,
                    "updated_at_ms": s.updated_at_ms
                }
            })
        })
        .collect();
    let goals: Vec<Value> = suite.list_records("goal").unwrap_or_default();
    let rooms: Vec<Value> = suite.list_records("agent_room").unwrap_or_default();
    let seq = latest_projection_sequence(store, "__proj__:__conversations__");
    Ok(json!({
        "revision": seq.max(1),
        "cursor": {
            "scope": {
                "type": "conversations",
                "conversation_id": Value::Null
            },
            "sequence": seq
        },
        "records": records,
        "sessions": sessions,
        "conversations": conversations,
        "goals": goals,
        "rooms": rooms
    }))
}

pub(super) fn dispatch_projection_cursor_wait(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let after = args.get("after");
    let scope = after
        .and_then(|a| a.get("scope"))
        .or_else(|| args.get("scope"))
        .cloned()
        .unwrap_or_else(|| {
            let cid = args.str_any(&["conversation_id"])
                .filter(|s| !s.trim().is_empty());
            if let Some(id) = cid {
                json!({"type": "conversation", "conversation_id": id})
            } else {
                json!({"type": "conversations", "conversation_id": Value::Null})
            }
        });
    let scope_type = scope.str_or(&["type"], "conversation");
    let conv_id = scope.str_any(&["conversation_id"])
        .filter(|s| !s.trim().is_empty());
    let after_seq = after
        .and_then(|a| a.get("sequence"))
        .or_else(|| args.get("after_seq"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let wait_ms = args.u64_any(&["wait_ms"])
        .unwrap_or(0)
        .min(250);
    let scope_key = projection_event_scope_key(scope_type, conv_id);
    let read_cursor_seq = || -> u64 {
        let proj = latest_projection_sequence(store, &scope_key);
        let raw = if scope_type == "conversation" {
            conv_id
                .map(|cid| latest_projection_sequence(store, cid))
                .unwrap_or(0)
        } else {
            0
        };
        proj.saturating_add(raw).max(after_seq)
    };
    let mut observed_epoch = projection_epoch();
    let mut seq = read_cursor_seq();
    if seq <= after_seq && wait_ms > 0 {
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(wait_ms);
        while seq <= after_seq && std::time::Instant::now() < deadline {
            wait_for_projection_change(observed_epoch, deadline);
            observed_epoch = projection_epoch();
            seq = read_cursor_seq();
        }
    }
    Ok(json!({
        "scope": scope,
        "sequence": seq.max(after_seq)
    }))
}

pub(super) fn dispatch_read_conversation_part_derivation(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let owner = args
        .get("owner")
        .ok_or(("invalid_argument", "missing 'owner'".into()))?;
    let conv_id = owner.req_str(&["conversation_id"], "invalid_argument", "missing owner.conversation_id")?;
    let msg_id = owner.req_str(&["message_id"], "invalid_argument", "missing owner.message_id")?;
    let part_id = owner.req_str(&["part_id"], "invalid_argument", "missing owner.part_id")?;
    let key = format!("part_derivation:{conv_id}:{msg_id}:{part_id}");
    let found = store
        .get_kv(&key)
        .storage_err()?;
    Ok(found.unwrap_or(Value::Null))
}

pub(super) fn dispatch_read_conversation_tool_source_range(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let owner = args
        .get("owner")
        .cloned()
        .ok_or(("invalid_argument", "missing 'owner'".into()))?;
    let conv_id = owner.req_str(&["conversation_id"], "invalid_argument", "missing owner.conversation_id")?;
    let msg_id = owner.req_str(&["message_id"], "invalid_argument", "missing owner.message_id")?;
    let part_id = owner.req_str(&["part_id"], "invalid_argument", "missing owner.part_id")?;
    let source_item_id = args.req_str(&["source_item_id", "sourceItemID"], "invalid_argument", "missing 'source_item_id'")?;
    let expected_revision = args.i64_any(&["expected_conversation_revision", "expectedConversationRevision"])
        .unwrap_or(1);
    let offset_bytes = args.u64_any(&["offset_bytes", "offsetBytes"])
        .unwrap_or(0) as usize;
    let limit_bytes = args.u64_any(&["limit_bytes", "limitBytes"])
        .unwrap_or(32_768)
        .clamp(1, 32_768) as usize;

    let body = store
        .get_kv(&format!(
            "tool_source_body:{conv_id}:{msg_id}:{part_id}:{source_item_id}"
        ))
        .ok()
        .flatten()
        .and_then(|v| {
            v.as_str()
                .map(ToString::to_string)
                .or_else(|| {
                    v.str_any(&["text"])
                        .map(ToString::to_string)
                })
                .or_else(|| Some(v.to_string()))
        })
        .unwrap_or_default();

    let total = body.len();
    let start = offset_bytes.min(total);
    let mut end = (start + limit_bytes).min(total);
    while end > start && !body.is_char_boundary(end) {
        end -= 1;
    }
    if end == start && start < total {
        end = (start + 1..=total)
            .find(|&i| body.is_char_boundary(i))
            .unwrap_or(total);
    }
    let slice = if start <= end && body.is_char_boundary(start) && body.is_char_boundary(end) {
        &body[start..end]
    } else {
        ""
    };
    let next_offset = start + slice.len();
    Ok(json!({
        "owner": owner,
        "source_item_id": source_item_id,
        "revision": expected_revision,
        "offset_bytes": start as u64,
        "next_offset_bytes": next_offset as u64,
        "total_utf8_bytes": total as u64,
        "text": slice,
        "end_of_content": next_offset == total
    }))
}

pub(super) fn dispatch_peek_agent_command(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let session_id = args.str_or(&["session_id", "conversation_id"], "");
    if session_id.is_empty() {
        return Ok(Value::Null);
    }
    let queue = store
        .get_kv(&format!("agent_cmd_queue:{session_id}"))
        .ok()
        .flatten()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    Ok(queue.into_iter().next().unwrap_or(Value::Null))
}

pub(super) fn dispatch_claim_next_agent_command(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let session_id = args.req_str(&["session_id", "conversation_id"], "invalid_argument", "missing 'session_id'")?;
    let lease_owner = args.req_str(&["lease_owner"], "invalid_argument", "missing 'lease_owner'")?;
    let now = args.i64_any(&["now_ms"])
        .unwrap_or_else(now_ms);
    let lease_until = args.i64_any(&["lease_until_ms"])
        .unwrap_or(now + 300_000)
        .max(now + 1);
    let key = format!("agent_cmd_queue:{session_id}");
    store.with_write_tx(|tx| {
        let mut queue: Vec<Value> = serde_json::from_value(tx.get_kv(&key)?.unwrap_or_else(|| json!([])))?;
        let Some(head) = queue.first_mut() else {
            return Ok(Value::Null);
        };
        let existing_owner = head.str_any(&["lease_owner"]);
        let existing_until = head.i64_any(&["lease_until_ms"])
            .unwrap_or(0);
        if existing_owner.is_some_and(|o| !o.is_empty() && o != lease_owner) && existing_until > now {
            return Ok(Value::Null);
        }
        let next_attempt = head.i64_any(&["delivery_attempt"])
            .unwrap_or(0)
            + 1;
        let cmd_id = head.str_any(&["command_id"])
            .map(ToString::to_string)
            .unwrap_or_else(new_id);
        let payload_json = head.str_any(&["payload_json"])
            .map(ToString::to_string)
            .unwrap_or_else(|| "{}".to_string());
        if let Some(obj) = head.as_object_mut() {
            obj.insert("session_id".into(), json!(session_id));
            obj.insert("command_id".into(), json!(cmd_id));
            obj.insert("lease_owner".into(), json!(lease_owner));
            obj.insert("lease_until_ms".into(), json!(lease_until));
            obj.insert("delivery_attempt".into(), json!(next_attempt));
            obj.insert("payload_json".into(), json!(payload_json));
        }
        let claimed = head.clone();
        tx.set_kv(&key, &Value::Array(queue))?;
        Ok(claimed)
    }).storage_err()
}

pub(super) fn dispatch_release_agent_command_lease(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let session_id = args.str_or(&["session_id", "conversation_id"], "");
    let command_id = args.str_or(&["command_id"], "");
    let lease_owner = args.str_or(&["lease_owner"], "");
    let key = format!("agent_cmd_queue:{session_id}");
    store.with_write_tx(|tx| {
        let mut queue: Vec<Value> = serde_json::from_value(tx.get_kv(&key)?.unwrap_or_else(|| json!([])))?;
        let mut released = false;
        for item in queue.iter_mut() {
            if item.str_any(&["command_id"]) == Some(command_id)
                && (lease_owner.is_empty()
                    || item.str_any(&["lease_owner"]) == Some(lease_owner))
            {
                if let Some(obj) = item.as_object_mut() {
                    obj.insert("lease_owner".into(), Value::Null);
                    obj.insert("lease_until_ms".into(), json!(0));
                }
                released = true;
            }
        }
        if released {
            tx.set_kv(&key, &Value::Array(queue))?;
        }
        Ok(json!({"ok": true, "released": released}))
    }).storage_err()
}

pub(super) fn dispatch_receive_remote_expert_parent_admission(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let expected_host = args.str_or(&["expected_source_host_id"], "");
    let expected_epoch = args.str_any(&["expected_source_store_epoch"]);
    let admission = args
        .get("admission")
        .cloned()
        .ok_or(("invalid_argument", "missing 'admission'".into()))?;
    if let (Some(exp), Some(actual)) = (
        expected_epoch,
        admission.str_any(&["source_store_epoch"]),
    ) {
        if exp != actual {
            return Err((
                "epoch_mismatch",
                format!(
                    "remote expert parent admission epoch mismatch: expected {exp}, got {actual}"
                ),
            ));
        }
    }
    let conv_id = admission
        .get("conversation_id")
        .or_else(|| admission.pointer("/identity/conversation_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let run_id = admission
        .get("run_id")
        .or_else(|| admission.pointer("/identity/run_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let key = format!("remote_expert_parent_admission:{expected_host}:{conv_id}:{run_id}");
    store
        .set_kv(&key, &admission)
        .storage_err()?;
    Ok(json!({
        "ok": true,
        "admitted": true,
        "source_host_id": expected_host,
        "admission": admission
    }))
}

pub(super) fn dispatch_read_admitted_remote_run_identity(
    store: &Store,
    args: &Value,
) -> Result<Value, (&'static str, String)> {
    let source_host = args.str_or(&["source_host_id"], "");
    let client_id = args.str_or(&["client_id"], "");
    let conv_id = args.req_str(&["conversation_id"], "invalid_argument", "missing 'conversation_id'")?;
    let run_id = args.req_str(&["run_id"], "invalid_argument", "missing 'run_id'")?;
    let asst_id = args.str_or(&["assistant_message_id"], "");

    let candidates = [
        store
            .get_kv(&format!("remote_sub_receipt:{conv_id}:{run_id}"))
            .ok()
            .flatten(),
        store
            .get_kv(&format!("observed_remote_run:{conv_id}:{run_id}"))
            .ok()
            .flatten(),
    ];
    for cand in candidates.into_iter().flatten() {
        if !matches!(nola_store::db::ConversationSourceOwner::from_admission(&cand),
            nola_store::db::ConversationSourceOwner::Remote { .. }) { continue; }
        let Some(ident) = cand.get("identity") else {
            continue;
        };
        let matches_host = source_host.is_empty()
            || ident.str_any(&["source_host_id"]) == Some(source_host);
        let matches_client = client_id.is_empty()
            || ident.str_any(&["client_id"]) == Some(client_id);
        let matches_conv = ident.str_any(&["conversation_id"]) == Some(conv_id);
        let matches_run = ident.str_any(&["submission_id"]) == Some(run_id);
        let matches_asst = asst_id.is_empty()
            || ident.str_any(&["assistant_message_id"]) == Some(asst_id);
        if matches_host && matches_client && matches_conv && matches_run && matches_asst {
            return Ok(ident.clone());
        }
    }
    Ok(Value::Null)
}
