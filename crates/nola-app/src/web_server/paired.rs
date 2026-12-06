// SPDX-License-Identifier: Apache-2.0
//! Paired mobile/remote host protocol helpers, task cancellation/guidance, resources, and tool plans.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use nola_engine::{AgentEvent, SubagentManager};
use nola_modules::ModulesSuite;
use nola_store::{EventPage, Store};
use nola_tools::ToolRegistry;
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};

use crate::daemon::live_journal::LiveJournalPublisher;
use crate::web_api::ensure_source_store_epoch;

use super::interactions::PendingInteractions;
use super::auth::{base64_decode, base64_encode};

pub(super) fn has_expected_host_id(body: &Value) -> bool {
    body.get("expected_host_id")
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty())
}

pub(super) fn wrap_paired_result(
    store: &Store,
    host_id: &str,
    body: &Value,
    result: Value,
) -> Value {
    if has_expected_host_id(body) {
        let source_store_epoch = ensure_source_store_epoch(store);
        json!({
            "source_host_id": host_id,
            "source_store_epoch": source_store_epoch,
            "result": result
        })
    } else {
        result
    }
}

pub(super) fn is_read_only_post(body: &Value) -> bool {
    let Some(obj) = body.as_object() else {
        return true;
    };
    if obj.is_empty() {
        return true;
    }
    if let Some(op) = obj
        .get("operation")
        .or_else(|| obj.get("action"))
        .and_then(|v| v.as_str())
    {
        if matches!(
            op.to_ascii_lowercase().as_str(),
            "read" | "get" | "fetch" | "list" | "journal" | "query" | "history"
        ) {
            return true;
        }
    }
    let mutation_keys = [
        "title",
        "isPinned",
        "selectedModelSource",
        "selectedModelId",
        "permissionProfile",
        "permission_profile",
        "reasoningEffort",
        "knowledge",
        "expectedRevision",
        "expected_revision",
        "content",
        "message",
        "text",
        "parts",
        "prompt",
        "user_message",
        "attachments",
    ];
    !mutation_keys.iter().any(|k| obj.contains_key(*k))
}

pub(super) fn is_conversations_list_read_post(body: &Value) -> bool {
    let Some(obj) = body.as_object() else {
        return false;
    };
    let explicit_op = obj
        .get("operation")
        .or_else(|| obj.get("action"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase());
    if let Some(ref op) = explicit_op {
        if matches!(
            op.as_str(),
            "read" | "get" | "fetch" | "list" | "journal" | "query"
        ) {
            return true;
        }
        if matches!(op.as_str(), "create" | "new" | "upsert") {
            return false;
        }
    }
    let has_query_marker = obj.contains_key("journal")
        || obj.contains_key("limit")
        || obj.contains_key("cursor")
        || obj.contains_key("after_seq")
        || obj.contains_key("afterSeq");
    if has_query_marker {
        return true;
    }
    if has_expected_host_id(body) {
        let has_create_title = obj
            .get("title")
            .and_then(|v| v.as_str())
            .is_some_and(|s| !s.trim().is_empty());
        return !has_create_title;
    }
    false
}

#[cfg(test)]
pub(super) fn is_messages_read_post(body: &Value) -> bool {
    is_messages_read_post_with_accept(body, false)
}

pub(super) fn is_messages_read_post_with_accept(body: &Value, accepts_sse: bool) -> bool {
    let Some(obj) = body.as_object() else {
        return true;
    };
    if let Some(op) = obj
        .get("operation")
        .or_else(|| obj.get("action"))
        .and_then(|v| v.as_str())
    {
        if matches!(
            op.to_ascii_lowercase().as_str(),
            "read" | "get" | "fetch" | "list" | "history" | "query"
        ) {
            return true;
        }
    }
    // macOS remote chat sends `messages: [...]`; iOS `resumeObservedRun` sends `expected_run_id`
    // with `Accept: text/event-stream`. Neither should be hijacked into JSON history reads!
    if obj
        .get("messages")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty())
    {
        return false;
    }
    if accepts_sse && obj.get("expected_run_id").is_some() {
        return false;
    }
    let has_text = ["content", "message", "text", "prompt", "user_message"]
        .iter()
        .any(|k| {
            obj.get(*k)
                .and_then(|v| v.as_str())
                .is_some_and(|s| !s.trim().is_empty())
        });
    let has_parts = obj
        .get("parts")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());
    let has_attachments = obj
        .get("attachments")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty());
    if has_text || has_parts || has_attachments {
        return false;
    }
    is_read_only_post(body) || has_expected_host_id(body)
}

pub(super) fn wrap_paired_envelope(store: &Store, host_id: &str, result: Value) -> Value {
    let source_store_epoch = ensure_source_store_epoch(store);
    json!({
        "source_host_id": host_id,
        "source_store_epoch": source_store_epoch,
        "result": result
    })
}

pub(super) fn is_assistant_journal_operation(body: &Value) -> bool {
    let Some(op) = body.get("operation").and_then(|v| v.as_str()) else {
        return false;
    };
    match op {
        "open_snapshot" | "release_snapshot" | "terminal_seal" | "terminal_manifest"
        | "admission_head" | "admissions" | "context_usage" | "heads" | "parts" | "changes"
        | "range" | "record_chunk" => true,
        "read" => body.get("after").is_some() || body.get("through").is_some(),
        _ => false,
    }
}

pub(super) fn is_paired_journal_operation(body: &Value) -> bool {
    if is_assistant_journal_operation(body) {
        return true;
    }
    let Some(op) = body.get("operation").and_then(|v| v.as_str()) else {
        return false;
    };
    if op == "task_child_window" {
        return true;
    }
    matches!(op, "prepare" | "observe" | "cancel")
        && body.get("identity").is_some_and(|v| v.is_object())
}

pub(super) fn handle_assistant_journal_http(
    store: &Store,
    suite: &ModulesSuite,
    host_id: &str,
    body: &Value,
    is_mobile: bool,
) -> Result<Value, (&'static str, String)> {
    let op = body.get("operation").and_then(|v| v.as_str()).unwrap_or("");
    let daemon_cmd = match op {
        "open_snapshot" => "open_assistant_journal_snapshot",
        "release_snapshot" => "release_assistant_journal_snapshot",
        "terminal_seal" => "local_assistant_run_terminal_seal",
        "terminal_manifest" => "read_local_assistant_run_terminal_manifest",
        "admission_head" => "local_run_message_admission_head",
        "admissions" => "read_run_message_admissions",
        "context_usage" => "local_run_context_usage",
        "heads" => "local_run_assistant_journal_heads",
        "read" => "read_assistant_journal",
        "parts" => "read_assistant_journal_parts",
        "changes" => "read_assistant_journal_part_changes",
        "range" => "read_assistant_journal_range",
        "record_chunk" => "read_assistant_journal_record_chunk",
        other => {
            return Err((
                "unsupported_journal_operation",
                format!("unsupported assistant journal operation '{other}'"),
            ))
        }
    };
    let result = crate::daemon::dispatch_command(store, suite, daemon_cmd, body)?;
    if is_mobile || has_expected_host_id(body) || is_paired_journal_operation(body) {
        Ok(wrap_paired_envelope(store, host_id, result))
    } else {
        Ok(result)
    }
}

pub(super) fn is_paired_task_cancellation_body(body: &Value) -> bool {
    let Some(obj) = body.as_object() else {
        return false;
    };
    let has_task = obj
        .get("taskId")
        .or_else(|| obj.get("task_id"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    let has_paired_field = obj.contains_key("hostId")
        || obj.contains_key("expected_host_id")
        || obj.contains_key("parentRunId")
        || obj.contains_key("parent_run_id")
        || obj.contains_key("receipt_only")
        || obj.contains_key("receiptOnly");
    has_task || has_paired_field
}

pub(super) fn handle_paired_task_cancellation(
    store: &Store,
    suite: &ModulesSuite,
    active_cancels: &Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    pending_interactions: &PendingInteractions,
    subagent_manager: Option<&Arc<Mutex<Option<Arc<SubagentManager>>>>>,
    host_id: &str,
    conv_id: &str,
    url_task_id: Option<&str>,
    body: &Value,
) -> (u16, Value) {
    let req_host_id = body
        .get("hostId")
        .or_else(|| body.get("expected_host_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(host_id);
    let task_id = url_task_id
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            body.get("taskId")
                .or_else(|| body.get("task_id"))
                .and_then(|v| v.as_str())
        })
        .unwrap_or("default");
    let parent_run_id = body
        .get("parentRunId")
        .or_else(|| body.get("parent_run_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let receipt_only = body
        .get("receipt_only")
        .or_else(|| body.get("receiptOnly"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if req_host_id != host_id
        || body
            .get("conversationId")
            .and_then(Value::as_str)
            .is_some_and(|id| id != conv_id)
        || body
            .get("taskId")
            .and_then(Value::as_str)
            .is_some_and(|id| id != task_id)
    {
        return (409, json!({"error": "task_owner_mismatch"}));
    }
    let mut task = match suite.get_record::<Value>("runtime_task", task_id) {
        Ok(Some(task)) => task,
        Ok(None) => {
            // Fall back to durable subagent tasks (`durable_task`), enforcing strict
            // `(conversation_id, task_id)` ownership via `parent_session_id == conv_id`.
            match store.get_module_record::<Value>("durable_task", task_id) {
                Ok(Some(mut durable)) => {
                    let owner = durable.get("parent_session_id").and_then(Value::as_str);
                    if owner != Some(conv_id) {
                        return (409, json!({"error": "task_owner_mismatch"}));
                    }
                    if !receipt_only {
                        let shared_mgr = subagent_manager
                            .and_then(|slot| slot.lock().ok().and_then(|g| g.clone()));
                        let stopped_via_mgr = shared_mgr
                            .as_ref()
                            .is_some_and(|mgr| mgr.stop_or_mark_cancelled(task_id).is_ok());
                        if !stopped_via_mgr {
                            let current_status = durable
                                .get("status")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if current_status == "running" {
                                durable["status"] = json!("stopped");
                                durable["cancelling"] = json!(false);
                                durable["active_tool"] = Value::Null;
                                if durable.get("ended_at_ms").is_none_or(Value::is_null) {
                                    durable["ended_at_ms"] = json!(now_ms());
                                }
                                durable["updated_at_ms"] = json!(now_ms());
                                durable["last_event_summary"] = json!("Stopped");
                                let _ = store.put_module_record("durable_task", task_id, &durable);
                            }
                        }
                    }
                    return (
                        200,
                        json!({
                            "ok": true,
                            "task_id": task_id,
                            "taskId": task_id,
                            "conversation_id": conv_id,
                            "conversationId": conv_id,
                            "status": "stopped",
                            "state": "cancelled",
                            "terminal": true,
                            "stopped": true,
                            "cancelRequested": true
                        }),
                    );
                }
                Ok(None) => return (404, json!({"error": "task_not_found"})),
                Err(err) => return (500, json!({"error": err.to_string()})),
            }
        }
        Err(err) => return (500, json!({"error": err.to_string()})),
    };
    let owner = task
        .get("parent_conversation_id")
        .or_else(|| task.get("owner_session_id"))
        .or_else(|| task.get("conversation_id"))
        .and_then(Value::as_str);
    let run = task
        .get("parent_run_id")
        .or_else(|| task.pointer("/parent_invocation/run_id"))
        .and_then(Value::as_str);
    if owner != Some(conv_id)
        || run.is_some_and(|id| !parent_run_id.is_empty() && id != parent_run_id)
    {
        return (409, json!({"error": "task_owner_mismatch"}));
    }
    let state = match task
        .get("status")
        .or_else(|| task.get("state"))
        .and_then(Value::as_str)
    {
        Some("completed" | "sealed") => "sealed",
        Some("failed" | "error") => "failed",
        Some("cancelled" | "canceled") => "cancelled",
        Some(
            s @ ("queued"
            | "running"
            | "retry_waiting"
            | "waiting_permission"
            | "suspended"
            | "awaiting_reconciliation"),
        ) => s,
        _ => return (409, json!({"error": "unknown_task_state"})),
    }
    .to_owned();
    let terminal = matches!(state.as_str(), "sealed" | "failed" | "cancelled");
    if !receipt_only && !terminal {
        let child = task
            .get("child_session_id")
            .or_else(|| task.get("child_conversation_id"))
            .and_then(Value::as_str)
            .unwrap_or(task_id);
        if child == conv_id {
            return (409, json!({"error": "task_owner_mismatch"}));
        }
        let child = child.to_owned();
        let ts = now_ms();
        match store.update_module_record("runtime_task", task_id, |row: &mut Value| {
            if *row != task {
                return false;
            }
            row["cancel_requested"] = json!(true);
            row["updated_at_ms"] = json!(ts);
            true
        }) {
            Ok(Some(updated)) => task = updated,
            Ok(None) => return (409, json!({"error": "task_changed"})),
            Err(err) => return (500, json!({"error": err.to_string()})),
        }
        let request = json!({"cancel_requested": true, "requested_at_ms": ts, "task_id": task_id});
        if let Err(err) = store.set_kv(&format!("cancel_requested:{child}"), &request) {
            return (500, json!({"error": err.to_string()}));
        }
        if let Some(flag) = active_cancels.lock().unwrap().get(&child) {
            flag.store(true, Ordering::Release);
        }
        pending_interactions.runtime.request_cancel(&child);
    }
    let cancel_requested = task["cancel_requested"].as_bool().unwrap_or(false);

    // Strict 8-key RemoteTaskCancellation / AppleTaskCancellationReceipt contract
    (
        200,
        json!({
            "hostId": host_id,
            "conversationId": conv_id,
            "parentRunId": parent_run_id,
            "taskId": task_id,
            "cancelRequested": cancel_requested,
            "terminal": terminal,
            "state": state,
            "applicationPending": false
        }),
    )
}

pub(super) fn is_task_guidance_post(body: &Value, accepts_sse: bool) -> bool {
    if accepts_sse {
        return false;
    }
    let Some(obj) = body.as_object() else {
        return false;
    };
    let has_task = obj
        .get("taskId")
        .or_else(|| obj.get("task_id"))
        .and_then(|v| v.as_str())
        .is_some_and(|s| !s.trim().is_empty());
    let has_guidance_shape = obj.contains_key("guidance")
        || obj.contains_key("messageId")
        || obj.contains_key("message_id")
        || obj.contains_key("parentRunId")
        || obj.contains_key("parent_run_id");
    has_task && has_guidance_shape
}

pub(super) fn handle_task_guidance_http(
    store: &Store,
    host_id: &str,
    conv_id: &str,
    body: &Value,
    receipt_only: bool,
) -> Value {
    let req_host_id = body
        .get("hostId")
        .or_else(|| body.get("expected_host_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(host_id);
    let task_id = body
        .get("taskId")
        .or_else(|| body.get("task_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let message_id = body
        .get("messageId")
        .or_else(|| body.get("message_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let parent_run_id = body
        .get("parentRunId")
        .or_else(|| body.get("parent_run_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let submitted_at_ms = body
        .get("submittedAtMs")
        .or_else(|| body.get("submitted_at_ms"))
        .and_then(|v| v.as_i64())
        .unwrap_or_else(now_ms);
    let content = body
        .get("message")
        .or_else(|| body.get("guidance"))
        .or_else(|| body.get("content"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let key = format!("task_guidance_receipt:{task_id}:{message_id}");
    let existing = store.get_kv(&key).ok().flatten();
    let guidance_val = if receipt_only {
        existing.unwrap_or(Value::Null)
    } else if let Some(found) = existing {
        found
    } else {
        let rec = json!({
            "task_id": task_id,
            "message_id": message_id,
            "owner_session_id": conv_id,
            "parent_turn_id": parent_run_id,
            "content": content,
            "submitted_at_ms": submitted_at_ms,
            "status": "accepted"
        });
        let _ = store.set_kv(&key, &rec);
        let _ = store.set_kv(&format!("task_guidance_receipt:{message_id}"), &rec);
        let _ = store.set_kv(&format!("task_guidance_receipt:{task_id}"), &rec);
        rec
    };

    json!({
        "hostId": req_host_id,
        "conversationId": conv_id,
        "taskId": task_id,
        "messageId": message_id,
        "guidance": guidance_val
    })
}

pub(super) fn handle_remote_submission_reconciliation(
    store: &Store,
    active_cancels: &Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    host_id: &str,
    conv_id: &str,
    body: &Value,
) -> Value {
    let op = body
        .get("operation")
        .and_then(|v| v.as_str())
        .unwrap_or("observe");
    let identity = body.get("identity").cloned().unwrap_or_else(|| json!({}));
    let raw_digest = body
        .get("request_digest")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let sub_id = identity
        .get("submission_id")
        .and_then(|v| v.as_str())
        .unwrap_or("default");
    let key = format!("remote_sub_server_receipt:{conv_id}:{sub_id}");

    if !matches!(op, "prepare" | "observe" | "cancel")
        || (!raw_digest.is_empty()
            && (raw_digest.len() != 64
                || !raw_digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))))
    {
        return json!({"error":"invalid_submission_request"});
    }
    if identity["source_host_id"] != host_id
        || identity["conversation_id"] != conv_id
        || [
            "submission_id",
            "client_id",
            "assistant_message_id",
            "user_message_id",
        ]
        .iter()
        .any(|key| identity[*key].as_str().is_none_or(|s| s.trim().is_empty()))
    {
        return json!({"error":"submission_identity_mismatch"});
    }
    let existing = match store.get_kv(&key) {
        Ok(value) => value,
        Err(e) => return json!({"error":"storage_error","message":e.to_string()}),
    };
    let digest = if op == "prepare" {
        sha256_hex(
            crate::daemon::canonical_json_value(&body["request"])
                .to_string()
                .as_bytes(),
        )
    } else {
        raw_digest.to_owned()
    };
    let legacy_prepare = op == "prepare"
        && existing.as_ref().is_some_and(|saved| {
            saved["request_digest"]
                == sha256_hex(format!("{conv_id}:{identity}:{}", body["request"]).as_bytes())
        });
    if op == "prepare"
        && !raw_digest.is_empty()
        && raw_digest != digest
        && !(legacy_prepare
            && existing
                .as_ref()
                .is_some_and(|saved| saved["request_digest"] == raw_digest))
    {
        return json!({"error":"submission_conflict"});
    }
    if let Some(mut saved) = existing {
        if saved["identity"] != identity || (!legacy_prepare && saved["request_digest"] != digest) {
            return json!({"error":"submission_conflict"});
        }
        if op == "cancel" && saved["phase"] == "prepared" {
            saved["phase"] = json!("cancelled");
            if let Err(e) = store.set_kv(&key, &saved) {
                return json!({"error":"storage_error","message":e.to_string()});
            }
        } else if op == "cancel"
            && saved["phase"] == "admitted"
            && store
                .get_kv(&format!("paired_worker:{conv_id}"))
                .ok()
                .flatten()
                .as_ref()
                .and_then(Value::as_str)
                == Some(sub_id)
        {
            let cancel_flag = active_cancels.lock().unwrap().get(conv_id).cloned();
            if let Some(flag) = cancel_flag {
                flag.store(true, Ordering::Release);
            }
        }
        return saved;
    }
    if op != "prepare" {
        return Value::Null;
    }
    let receipt = json!({"protocol_version":1,"identity":identity,"request_digest":digest,
        "phase":"prepared","admission":null,"rejection_code":null});
    if let Err(e) = store.set_kv(&key, &receipt) {
        return json!({"error":"storage_error","message":e.to_string()});
    }
    receipt
}

/// A paired client can only recover the turn and assistant message it actually submitted.
pub(super) fn paired_run_observation(
    store: &Store,
    host: &str,
    conv: &str,
    client: &str,
    expected: Option<&str>,
    assistant: Option<&str>,
    workers: &Mutex<BTreeMap<String, Arc<AtomicBool>>>,
    pending: &PendingInteractions,
) -> Result<Value, String> {
    let get = |key: String| store.get_kv(&key).map_err(|e| e.to_string());
    let latest = get(format!("paired_latest:{conv}:{client}"))?;
    let run = expected.or_else(|| latest.as_ref()?.as_str());
    let envelope = |result: Value| json!({"source_host_id":host,"conversation_id":conv,"client_id":client,"result":result});
    let Some(run) = run else {
        return Ok(envelope(Value::Null));
    };
    let saved = get(format!("remote_sub_server_receipt:{conv}:{run}"))?.unwrap_or(Value::Null);
    let id = &saved["identity"];
    if id["source_host_id"] != host
        || id["client_id"] != client
        || id["conversation_id"] != conv
        || assistant.is_some_and(|value| id["assistant_message_id"] != value)
        || !saved["admission"].is_object()
    {
        return if expected.is_some() {
            Err("requested run has no matching admission".into())
        } else {
            Ok(envelope(Value::Null))
        };
    }
    let worker_present = workers.lock().unwrap().contains_key(conv);
    let paired_worker = if worker_present {
        get(format!("paired_worker:{conv}"))?
    } else {
        None
    };
    let seal = get(format!("run_terminal_seal:{conv}:{run}"))?.unwrap_or(Value::Null);
    let active = worker_present && paired_worker.as_ref().and_then(Value::as_str) == Some(run);
    // Publish a terminal observation only after the worker has released the composer.
    let seal = if active { Value::Null } else { seal };
    let permissions = if active && seal.is_null() {
        pending.pending_permissions_list(conv, run, host, client)
    } else {
        Vec::new()
    };
    let (status, worker, recovery) = if !seal.is_null() {
        ("sealed", "absent", "terminal")
    } else if active {
        ("running", "running", "observe")
    } else {
        ("running", "absent", "inconsistent")
    };
    Ok(envelope(json!({
        "protocol_version":1,"client_id":client,"conversation_id":conv,"run_id":run,
        "assistant_message_id":id["assistant_message_id"],"status":status,"worker":{"state":worker,"generation":null},
        "recovery":recovery,"permissions":permissions,"can_submit":!seal.is_null() && !worker_present,
        "admission":saved["admission"],"terminal_seal":seal,"context_usage":null,"submission_receipt":saved
    })))
}

pub(super) struct PairedTurnJournal {
    publisher: LiveJournalPublisher,
    pub(super) receipt: Value,
}

impl PairedTurnJournal {
    fn new_internal(run: Value, receipt: Value, source_host_id: String) -> Self {
        Self {
            publisher: LiveJournalPublisher::new(run, source_host_id, 1, None),
            receipt,
        }
    }

    pub(super) fn admit(
        store: &Store,
        host: &str,
        conv: &str,
        body: &Value,
        user_text: &str,
    ) -> Result<Option<Self>, String> {
        let Some(digest) = body["request_digest"].as_str() else {
            return Ok(None);
        };
        let run = body["submission_id"]
            .as_str()
            .ok_or("missing submission_id")?;
        let key = format!("remote_sub_server_receipt:{conv}:{run}");
        let epoch = ensure_source_store_epoch(store);
        let mut frozen = body.clone();
        frozen
            .as_object_mut()
            .ok_or("invalid submission request")?
            .remove("request_digest");
        let computed = sha256_hex(
            crate::daemon::canonical_json_value(&frozen)
                .to_string()
                .as_bytes(),
        );
        let (snapshot,receipt) = store.with_write_tx(|tx| {
            let stored = tx.get_kv(&key)?;
            let identity = stored.as_ref().map(|r|r["identity"].clone()).unwrap_or_else(|| json!({
                "source_host_id":body["expected_host_id"],"conversation_id":conv,"client_id":body["client_id"],
                "submission_id":run,"user_message_id":body["user_message_id"],"assistant_message_id":body["assistant_message_id"]
            }));
            // Stored prepares from the 2.0 Host may have signed the additional owner envelope.
            if computed != digest && !(stored.is_some() && sha256_hex(format!("{conv}:{identity}:{frozen}").as_bytes()) == digest) {
                return Err(nola_store::StoreError::Other("frozen request differs from submission digest".into()));
            }
            let mut saved = stored.unwrap_or_else(|| json!({"protocol_version":1,"phase":"prepared","identity":identity,
                "request_digest":digest,"admission":null,"rejection_code":null}));
            if saved["phase"] != "prepared" || saved["request_digest"] != digest || identity["source_host_id"] != host
                || identity["conversation_id"] != conv || identity["submission_id"] != run || run.is_empty()
                || identity["client_id"].as_str().is_none_or(str::is_empty)
                || identity["user_message_id"].as_str().is_none_or(str::is_empty)
                || identity["assistant_message_id"].as_str().is_none_or(str::is_empty)
                || identity["assistant_message_id"] == identity["user_message_id"]
                || identity["assistant_message_id"] != body["assistant_message_id"] || identity["user_message_id"] != body["user_message_id"]
                || body["client_id"].as_str().is_some_and(|c| identity["client_id"] != c)
                || body["conversationId"].as_str().is_some_and(|c| c != conv)
                || body["expected_host_id"].as_str().is_some_and(|h| h != host) {
                return Err(nola_store::StoreError::Other("submission is already admitted, cancelled, or mismatched".into()));
            }
            let client = identity["client_id"].as_str().unwrap_or_default().to_owned();
            if let Some(command) = body["queued_user_command_id"].as_str() {
                let key = super::paired_ui_queue_key(conv, &client);
                if command != run || identity["user_message_id"] != format!("ui:{run}:user") {
                    return Err(nola_store::StoreError::Other("queued action identity mismatch".into()));
                }
                nola_modules::a2ui::consume_ui_action(tx, &key, command, Some(user_text), None)?;
            }
            let assistant = &identity["assistant_message_id"];
            let journal = json!({"source_store_epoch":epoch,"conversation_id":conv,"run_id":run,"assistant_message_id":assistant});
            let created_at = now_ms();
            let snapshot = json!({"created_at_ms":created_at,"conversation_id":conv,"session_id":conv,"run_id":run,"assistant_message_id":assistant,"journal_identity":journal});
            let head = json!({"identity":journal,"sequence":"1","record_digest":digest});
            let admission_record = json!({
                "sequence": head["sequence"], "identity": journal, "user_message_id": identity["user_message_id"],
                "assistant_message_id": assistant, "user_text": user_text, "created_at_ms": created_at,
                "record_digest": head["record_digest"]
            });
            saved["admission"] = head.clone();
            saved["phase"] = json!("admitted");
            tx.set_kv(&format!("run_admission_head:{conv}:{run}"),&head)?;
            tx.set_kv(&format!("run_admissions:{conv}:{run}"), &json!([admission_record]))?;
            tx.set_kv(&format!("paired_latest:{conv}:{client}"),&json!(run))?;
            tx.set_kv(&format!("paired_worker:{conv}"),&json!(run))?;
            tx.set_kv(&key,&saved)?;
            Ok((snapshot,saved))
        }).map_err(|e|e.to_string())?;
        Ok(Some(Self::new_internal(snapshot, receipt, host.to_owned())))
    }

    /// Incrementally publish live canonical journal parts (`reasoning`, `tool`, `text`)
    /// via the unified `LiveJournalPublisher`.
    pub(super) fn on_agent_event(&mut self, store: &Store, ev: &AgentEvent) -> Vec<Value> {
        self.publisher.on_agent_event(store, ev)
    }

    pub(super) fn finish(
        turn: Option<Self>,
        store: &Store,
        status: &str,
        text: &str,
        reasoning: &str,
    ) {
        let _ = Self::finish_and_frames(turn, store, status, text, reasoning);
    }

    pub(super) fn finish_and_frames(
        turn: Option<Self>,
        store: &Store,
        status: &str,
        text: &str,
        reasoning: &str,
    ) -> Vec<Value> {
        let Some(mut turn) = turn else {
            return Vec::new();
        };
        turn.publisher
            .finish_and_seal(store, status, text, reasoning, true)
    }
}

/// Reconcile any orphaned `paired_worker:<conversation_id>` markers left behind by
/// a previous crashed (`SIGKILL` / power loss) Host process. Because no in-memory
/// worker can survive a process restart, any unsealed run owned by an orphaned
/// worker is deterministically finalized as `failed` with a durable terminal seal
/// and `turn_failed` session event so clients can recover via `observeRun` and
/// continue multi-turn conversations cleanly without `inconsistent` or `parentChanged`.
pub(super) fn reconcile_orphaned_paired_workers(store: &Store) -> usize {
    let entries = match store.list_kv_prefix("paired_worker:") {
        Ok(items) => items,
        Err(_) => return 0,
    };
    let mut reconciled = 0usize;
    for (key, val) in entries {
        let Some(conv_id) = key.strip_prefix("paired_worker:") else {
            continue;
        };
        let _ = store.delete_kv(&key);
        let Some(run_id) = val.as_str().filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let existing_seal = store
            .get_kv(&format!("run_terminal_seal:{conv_id}:{run_id}"))
            .ok()
            .flatten()
            .filter(|v| !v.is_null());
        if existing_seal.is_some() {
            continue;
        }
        let receipt = store
            .get_kv(&format!("remote_sub_server_receipt:{conv_id}:{run_id}"))
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        let admission_head = store
            .get_kv(&format!("run_admission_head:{conv_id}:{run_id}"))
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        let assistant_id = receipt
            .pointer("/identity/assistant_message_id")
            .or_else(|| admission_head.pointer("/identity/assistant_message_id"))
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("{run_id}:assistant"));
        let journal = admission_head
            .get("identity")
            .cloned()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| {
                json!({
                    "conversation_id": conv_id,
                    "run_id": run_id,
                    "assistant_message_id": assistant_id
                })
            });
        let created_at = store
            .get_kv(&format!("run_admissions:{conv_id}:{run_id}"))
            .ok()
            .flatten()
            .and_then(|v| v.as_array().and_then(|a| a.first()).cloned())
            .and_then(|a| a.get("created_at_ms").and_then(Value::as_i64))
            .unwrap_or_else(now_ms);
        let turn = PairedTurnJournal::new_internal(
            json!({
                "created_at_ms": created_at,
                "conversation_id": conv_id,
                "session_id": conv_id,
                "run_id": run_id,
                "assistant_message_id": assistant_id,
                "journal_identity": journal
            }),
            receipt,
            String::new(),
        );
        PairedTurnJournal::finish(Some(turn), store, "failed", "", "");
        let (msgs, _) = crate::web_api::reconstruct_v2_messages(store, conv_id);
        let last_is_assistant = msgs
            .last()
            .and_then(|m| m.get("role").and_then(Value::as_str))
            == Some("assistant");
        if !last_is_assistant {
            let ce = nola_types::CanonicalError::from_code(
                "host_restarted",
                "Host restarted during generation",
            );
            let _ = store.append_event(
                conv_id,
                "turn_failed",
                json!({
                    "type": "turn_failed",
                    "session_id": conv_id,
                    "code": ce.code,
                    "message": "Host restarted during generation",
                    "error": "Host restarted during generation",
                    "raw_error": "host_restarted",
                    "error_detail": ce,
                    "partial_text_len": 0
                }),
                50_000,
            );
        }
        eprintln!(
            "[nola-web] WARN reconciled orphaned paired worker run after host restart: conv={conv_id} run={run_id}"
        );
        reconciled += 1;
    }
    reconciled
}

pub(super) fn percent_encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        let unreserved = b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~');
        if unreserved {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub(super) fn extract_resource_raw_bytes(res: &Value) -> Option<Vec<u8>> {
    if let Some(b64) = res
        .get("data_base64")
        .or_else(|| res.get("dataBase64"))
        .or_else(|| res.get("content_base64"))
        .or_else(|| res.get("data"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        let cleaned = b64.split_once(",").map(|(_, rest)| rest).unwrap_or(b64);
        if let Ok(bytes) = base64_decode(cleaned) {
            return Some(bytes);
        }
    }
    if let Some(data_url) = res
        .get("dataUrl")
        .or_else(|| res.get("data_url"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        if let Some((_, b64)) = data_url.split_once(",") {
            if let Ok(bytes) = base64_decode(b64) {
                return Some(bytes);
            }
        }
    }
    if let Some(text) = res
        .get("extracted_text")
        .or_else(|| res.get("text"))
        .or_else(|| res.get("content"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        return Some(text.as_bytes().to_vec());
    }
    None
}

pub(super) fn normalize_canonical_resource(
    conv_id: &str,
    rid: &str,
    raw: &Value,
    include_data: bool,
) -> Value {
    let display_name = raw
        .get("displayName")
        .or_else(|| raw.get("filename"))
        .or_else(|| raw.get("name"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("document.pdf");
    let display_name: String = display_name.chars().take(256).collect();
    let mime_type = raw
        .get("mimeType")
        .or_else(|| raw.get("mime_type"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if display_name.to_ascii_lowercase().ends_with(".pdf") {
                "application/pdf"
            } else {
                "application/octet-stream"
            }
        });
    let raw_bytes = extract_resource_raw_bytes(raw);
    let byte_count = raw
        .get("byteCount")
        .or_else(|| raw.get("size_bytes"))
        .or_else(|| raw.get("size"))
        .and_then(|v| v.as_u64())
        .filter(|&n| n > 0)
        .or_else(|| raw_bytes.as_ref().map(|b| b.len() as u64))
        .unwrap_or(1);
    let sha256 = raw
        .get("sha256")
        .and_then(|v| v.as_str())
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            if let Some(ref b) = raw_bytes {
                nola_types::sha256_hex(b)
            } else {
                nola_types::sha256_hex(format!("{conv_id}:{rid}:{display_name}").as_bytes())
            }
        });
    let preview_url = format!(
        "/api/chat/conversations/{}/resources/{}",
        percent_encode_path_segment(conv_id),
        percent_encode_path_segment(rid)
    );

    let mut obj = raw.as_object().cloned().unwrap_or_default();
    if !include_data {
        obj.remove("data_base64");
        obj.remove("dataBase64");
        obj.remove("content_base64");
        obj.remove("dataUrl");
        obj.remove("data_url");
        obj.remove("data");
    }
    obj.insert("id".into(), json!(rid));
    obj.insert("resourceId".into(), json!(rid));
    obj.insert("conversationId".into(), json!(conv_id));
    obj.insert("displayName".into(), json!(display_name));
    obj.insert("mimeType".into(), json!(mime_type));
    obj.insert("byteCount".into(), json!(byte_count));
    obj.insert("sha256".into(), json!(sha256));
    obj.insert("previewUrl".into(), json!(preview_url));
    Value::Object(obj)
}

pub(super) fn store_conversation_resource_upload(
    store: &Store,
    conv_id: &str,
    body: &Value,
) -> Result<Value, String> {
    let display_name = body
        .get("displayName")
        .or_else(|| body.get("filename"))
        .or_else(|| body.get("name"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("document.pdf");
    let b64 = body
        .get("dataBase64")
        .or_else(|| body.get("data_base64"))
        .or_else(|| body.get("content_base64"))
        .or_else(|| body.get("base64"))
        .or_else(|| body.get("data"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing dataBase64".to_string())?;
    let bytes = base64_decode(b64)?;
    if bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 {
        return Err("resource size must be between 1 byte and 8 MiB".into());
    }
    let resource_id = body
        .get("resourceId")
        .or_else(|| body.get("resource_id"))
        .or_else(|| body.get("id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let mime_type = body
        .get("mimeType")
        .or_else(|| body.get("mime_type"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("application/pdf");
    let digest = nola_types::sha256_hex(&bytes);
    let ts = now_ms();
    let record = json!({
        "resource_id": resource_id,
        "resourceId": resource_id,
        "id": resource_id,
        "conversation_id": conv_id,
        "conversationId": conv_id,
        "kind": "pdf",
        "mime_type": mime_type,
        "mimeType": mime_type,
        "filename": display_name,
        "displayName": display_name,
        "size_bytes": bytes.len() as u64,
        "byteCount": bytes.len() as u64,
        "sha256": digest,
        "data_base64": base64_encode(&bytes),
        "created_at_ms": ts,
        "updated_at_ms": ts
    });
    store
        .put_module_record(
            "conversation_resource",
            &format!("{conv_id}:{resource_id}"),
            &record,
        )
        .map_err(|e| e.to_string())?;
    Ok(normalize_canonical_resource(
        conv_id,
        &resource_id,
        &record,
        false,
    ))
}

pub(super) fn collect_conversation_resources_inner(
    store: &Store,
    conv_id: &str,
    include_data: bool,
) -> Vec<Value> {
    let mut resources: Vec<Value> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    if let Ok(module_recs) = store.list_module_records::<Value>("conversation_resource") {
        for (idx, res) in module_recs.into_iter().enumerate() {
            let matches_conv = res
                .get("conversation_id")
                .or_else(|| res.get("conversationId"))
                .and_then(|v| v.as_str())
                == Some(conv_id);
            if !matches_conv {
                continue;
            }
            let rid = res
                .get("resourceId")
                .or_else(|| res.get("resource_id"))
                .or_else(|| res.get("id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("mod-res-{idx}"));
            if seen_ids.insert(rid.clone()) {
                resources.push(normalize_canonical_resource(
                    conv_id,
                    &rid,
                    &res,
                    include_data,
                ));
            }
        }
    }

    if let Ok(Some(Value::Array(saved))) = store.get_kv(&format!("conv_resources:{conv_id}")) {
        for (idx, res) in saved.into_iter().enumerate() {
            let rid = res
                .get("resourceId")
                .or_else(|| res.get("id"))
                .or_else(|| res.get("resource_id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("kv-res-{idx}"));
            if seen_ids.insert(rid.clone()) {
                resources.push(normalize_canonical_resource(
                    conv_id,
                    &rid,
                    &res,
                    include_data,
                ));
            }
        }
    }

    if let Ok(EventPage::Events(events)) = store.events_after(conv_id, 0, 2000) {
        for ev in events {
            if let Some(attachments) = ev.payload.get("attachments").and_then(|v| v.as_array()) {
                for (idx, att) in attachments.iter().enumerate() {
                    let rid = att
                        .get("resourceId")
                        .or_else(|| att.get("id"))
                        .or_else(|| att.get("resource_id"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("res-{}-{idx}", ev.seq));
                    if seen_ids.insert(rid.clone()) {
                        let mut entry = att.clone();
                        if let Some(obj) = entry.as_object_mut() {
                            obj.entry("seq".to_string())
                                .or_insert_with(|| json!(ev.seq));
                        }
                        resources.push(normalize_canonical_resource(
                            conv_id,
                            &rid,
                            &entry,
                            include_data,
                        ));
                    }
                }
            }
            if let Some(res) = ev.payload.get("resource").filter(|v| v.is_object()) {
                let rid = res
                    .get("resourceId")
                    .or_else(|| res.get("id"))
                    .or_else(|| res.get("resource_id"))
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("res-{}", ev.seq));
                if seen_ids.insert(rid.clone()) {
                    resources.push(normalize_canonical_resource(
                        conv_id,
                        &rid,
                        res,
                        include_data,
                    ));
                }
            }
        }
    }
    resources
}

pub(super) fn collect_conversation_resources_raw(store: &Store, conv_id: &str) -> Vec<Value> {
    collect_conversation_resources_inner(store, conv_id, true)
}

pub(super) fn collect_conversation_resources(store: &Store, conv_id: &str) -> Vec<Value> {
    collect_conversation_resources_inner(store, conv_id, false)
}

pub(super) fn build_paired_tool_plan(
    suite: &Arc<ModulesSuite>,
    host_id: &str,
    body: &Value,
    manifest_id: String,
) -> Value {
    let mut reg = ToolRegistry::with_builtin_tools();
    suite.register_tools(&mut reg);
    let specs = reg.all_specs();
    let issued_at_ms = now_ms();
    let expires_at_ms = issued_at_ms.saturating_add(300_000);
    let client_id = body
        .get("client_id")
        .or_else(|| body.get("clientId"))
        .or_else(|| body.pointer("/reference/client_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("nola-client");
    let session_id = body
        .get("session_id")
        .or_else(|| body.get("sessionId"))
        .or_else(|| body.get("conversation_id"))
        .or_else(|| body.pointer("/reference/session_id"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("default-session");
    let tools: Vec<Value> = specs
        .iter()
        .map(|s| {
            json!({
                "tool_id": s.schema.name,
                "route": "agent_host",
                "schema": {
                    "type": "function",
                    "function": {
                        "name": s.schema.name,
                        "description": s.schema.description,
                        "parameters": s.schema.parameters
                    }
                }
            })
        })
        .collect();
    let catalog_bytes = serde_json::to_vec(&tools).unwrap_or_default();
    let catalog_revision = sha256_hex(&catalog_bytes);
    json!({
        "schema_version": 1,
        "reference": {
            "manifest_id": manifest_id,
            "host_id": host_id,
            "client_id": client_id,
            "session_id": session_id,
            "catalog_revision": catalog_revision
        },
        "issued_at_ms": issued_at_ms,
        "expires_at_ms": expires_at_ms,
        "tools": tools
    })
}

pub(super) fn parse_permission_resolution(body: &Value) -> Option<(bool, &'static str)> {
    if ["instruction", "intervention"].iter().any(|key| {
        body.get(*key).is_some() || body.get("resolution").and_then(|r| r.get(*key)).is_some()
    }) || body.pointer("/resolution/type").and_then(Value::as_str) == Some("intervention") {
        return None;
    }
    if let Some(decision) = body
        .pointer("/resolution/decision")
        .or_else(|| body.get("decision"))
        .and_then(|v| v.as_str())
    {
        match decision.trim().to_ascii_lowercase().as_str() {
            "allow_once" | "approve_once" => return Some((true, "once")),
            "allow_conversation" | "allow_session" => return Some((true, "session")),
            "allow_always" => return Some((true, "always")),
            "deny" | "reject" => return Some((false, "once")),
            _ => return None,
        }
    }
    let allow = body
        .get("allow")
        .or_else(|| body.get("approved"))
        .and_then(|v| v.as_bool())?;
    let scope = match body
        .get("scope")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("always") | Some("allow_always") => "always",
        Some("session") | Some("conversation") => "session",
        Some("once") | None => "once",
        _ => return None,
    };
    Some((allow, scope))
}
