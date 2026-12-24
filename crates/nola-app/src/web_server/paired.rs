// SPDX-License-Identifier: Apache-2.0
//! Paired mobile/remote host protocol helpers, task cancellation/guidance, resources, and tool plans.

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use nola_engine::{AgentEvent, ConversationRuntime, SubagentManager};
use nola_modules::ModulesSuite;
use nola_store::{EventPage, Store};
use nola_types::{new_id, now_ms, sha256_hex};
use serde_json::{json, Value};

use crate::daemon::live_journal::LiveJournalPublisher;
use crate::json_args::JsonValueExt;
use crate::web_api::ensure_source_store_epoch;
use super::auth::{base64_decode, base64_encode};
use super::interactions::pending_permissions_list;

pub(super) fn has_expected_host_id(body: &Value) -> bool {
    body.str_any(&["expected_host_id"]).is_some_and(|s| !s.trim().is_empty())
}

pub(super) fn wrap_paired_envelope(store: &Store, host_id: &str, result: Value) -> Value {
    json!({ "source_host_id": host_id, "source_store_epoch": ensure_source_store_epoch(store), "result": result })
}

pub(super) fn wrap_paired_result(store: &Store, host_id: &str, body: &Value, result: Value) -> Value {
    if has_expected_host_id(body) { wrap_paired_envelope(store, host_id, result) } else { result }
}

pub(super) fn is_read_only_post(body: &Value) -> bool {
    let Some(obj) = body.as_object() else { return true };
    if obj.is_empty() { return true; }
    if obj.str_any(&["operation", "action"]).is_some_and(|op| {
        matches!(op.to_ascii_lowercase().as_str(), "read" | "get" | "fetch" | "list" | "journal" | "query" | "history")
    }) { return true; }
    const MUTATION_KEYS: &[&str] = &[
        "title", "isPinned", "executionBackend", "execution_backend", "selectedModelSource", "selectedModelId", "permissionProfile",
        "permission_profile", "reasoningEffort", "knowledge", "expectedRevision", "expected_revision",
        "content", "message", "text", "parts", "prompt", "user_message", "attachments",
    ];
    !MUTATION_KEYS.iter().any(|k| obj.contains_key(*k))
}

pub(super) fn is_conversations_list_read_post(body: &Value) -> bool {
    let Some(obj) = body.as_object() else { return false };
    if let Some(op) = obj.str_any(&["operation", "action"]).map(|s| s.trim().to_ascii_lowercase()) {
        if matches!(op.as_str(), "read" | "get" | "fetch" | "list" | "journal" | "query") { return true; }
        if matches!(op.as_str(), "create" | "new" | "upsert") { return false; }
    }
    if ["journal", "limit", "cursor", "after_seq", "afterSeq"].iter().any(|k| obj.contains_key(*k)) { return true; }
    has_expected_host_id(body) && obj.str_any(&["title"]).is_none_or(|s| s.trim().is_empty())
}

pub(super) fn is_messages_read_post_with_accept(body: &Value, accepts_sse: bool) -> bool {
    let Some(obj) = body.as_object() else { return true };
    if obj.str_any(&["operation", "action"]).is_some_and(|op| {
        matches!(op.to_ascii_lowercase().as_str(), "read" | "get" | "fetch" | "list" | "history" | "query")
    }) { return true; }
    if obj.arr_any(&["messages"]).is_some_and(|a| !a.is_empty()) { return false; }
    if accepts_sse && obj.get("expected_run_id").is_some() { return false; }
    let has_text = ["content", "message", "text", "prompt", "user_message"]
        .iter().any(|k| obj.get(*k).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()));
    let has_parts = obj.arr_any(&["parts"]).is_some_and(|a| !a.is_empty());
    let has_attachments = obj.arr_any(&["attachments"]).is_some_and(|a| !a.is_empty());
    if has_text || has_parts || has_attachments { return false; }
    is_read_only_post(body) || has_expected_host_id(body)
}

pub(super) fn is_assistant_journal_operation(body: &Value) -> bool {
    match body.str_any(&["operation"]) {
        Some("open_snapshot" | "release_snapshot" | "terminal_seal" | "terminal_manifest"
            | "admission_head" | "admissions" | "context_usage" | "heads" | "parts" | "changes"
            | "range" | "record_chunk") => true,
        Some("read") => body.get("after").is_some() || body.get("through").is_some(),
        _ => false,
    }
}

pub(super) fn is_paired_journal_operation(body: &Value) -> bool {
    if is_assistant_journal_operation(body) { return true; }
    match body.str_any(&["operation"]) {
        Some("task_child_window") => true,
        Some("prepare" | "observe" | "cancel") => body.get("identity").is_some_and(Value::is_object),
        _ => false,
    }
}

pub(super) fn handle_assistant_journal_http(
    store: &Store, suite: &ModulesSuite, host_id: &str, body: &Value, is_mobile: bool,
) -> Result<Value, (&'static str, String)> {
    let op = body.str_or(&["operation"], "");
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
        other => return Err(("unsupported_journal_operation", format!("unsupported assistant journal operation '{other}'"))),
    };
    let mut result = crate::daemon::dispatch_command(store, suite, daemon_cmd, body)?;
    let fallback_conv_id = [
        "/snapshot/identity/conversation_id", "/snapshot/at/identity/conversation_id",
        "/at/identity/conversation_id", "/identity/conversation_id", "/conversation_id",
    ].iter().find_map(|p| body.pointer(p).and_then(Value::as_str)).filter(|s| !s.trim().is_empty());
    match op {
        "parts" => {
            if let Some(parts) = result.get_mut("parts").and_then(Value::as_array_mut) {
                for part in parts { enrich_paired_journal_part(store, part, fallback_conv_id); }
            }
        }
        "changes" => {
            if let Some(changes) = result.get_mut("changes").and_then(Value::as_array_mut) {
                for change in changes {
                    if let Some(head) = change.get_mut("head") { enrich_paired_journal_part(store, head, fallback_conv_id); }
                }
            }
        }
        "range" => enrich_paired_journal_range(store, body, &mut result, fallback_conv_id),
        _ => {}
    }
    if is_mobile || has_expected_host_id(body) || is_paired_journal_operation(body) {
        Ok(wrap_paired_envelope(store, host_id, result))
    } else {
        Ok(result)
    }
}

fn build_artifact_url(conv_id: &str, artifact_id: &str) -> String {
    format!("/api/chat/conversations/{}/artifacts/{}", percent_encode_path_segment(conv_id), percent_encode_path_segment(artifact_id))
}

fn filename_from_file_uri(uri: &str) -> Option<&str> {
    let trimmed = uri.strip_prefix("file://")?.trim_end_matches('/');
    let name = trimmed.rsplit('/').next().unwrap_or(trimmed).trim();
    (!name.is_empty()).then_some(name)
}

fn enrich_tool_artifact_entry(entry: &mut Value, conv_id: &str) -> bool {
    let Some(obj) = entry.as_object_mut() else { return false };
    if obj.get("artifact_url").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) { return false; }
    let uri = obj.get("uri").and_then(|v| v.get("value").or(Some(v))).and_then(Value::as_str).map(str::trim);
    let artifact_id = obj.get("attachment_id").or_else(|| obj.get("id")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
        .or_else(|| obj.get("name").and_then(|v| v.get("value").or(Some(v))).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
        .or_else(|| uri.and_then(filename_from_file_uri));
    let Some(aid) = artifact_id else { return false };
    obj.insert("artifact_url".into(), json!(build_artifact_url(conv_id, aid)));
    true
}

fn enrich_tool_artifacts_json(raw_text: &str, conv_id: &str) -> Option<String> {
    let mut parsed: Value = serde_json::from_str(raw_text).ok()?;
    let artifacts = parsed.get_mut("artifacts").and_then(Value::as_array_mut)?;
    let mut changed = false;
    for entry in artifacts { if enrich_tool_artifact_entry(entry, conv_id) { changed = true; } }
    changed.then(|| serde_json::to_string(&parsed).ok()).flatten()
}

fn load_journal_body_text(store: &Store, conv_id: &str, run_id: &str, part_id: &str, content_id: &str, content_root: Option<&str>) -> Option<String> {
    if let Some(root) = content_root.filter(|s| !s.trim().is_empty()) {
        let key = format!("assistant_journal_content_by_root:{conv_id}:{run_id}:{part_id}:{content_id}:{root}");
        if let Some(text) = store.get_kv(&key).ok().flatten().and_then(|v| v.str_any(&["text"]).map(ToString::to_string)) {
            return Some(text);
        }
    }
    store.get_kv(&format!("assistant_journal_content:{conv_id}:{run_id}:{part_id}:{content_id}")).ok().flatten()
        .and_then(|v| v.str_any(&["text"]).map(ToString::to_string))
}

fn enrich_paired_journal_part(store: &Store, part: &mut Value, fallback_conv_id: Option<&str>) {
    let Some(conv_id) = part.pointer("/identity/conversation_id").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
        .or(fallback_conv_id).map(ToString::to_string) else { return };
    let run_id = part.pointer("/identity/run_id").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(ToString::to_string);
    let part_id = part.str_non_empty(&["part_id"]).map(ToString::to_string);

    if part.pointer("/metadata/kind").and_then(Value::as_str) == Some("attachment") {
        if let Some(data) = part.pointer_mut("/metadata/data").and_then(Value::as_object_mut) {
            if !data.get("artifact_url").and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty()) {
                let uri = data.get("uri").and_then(|v| v.get("value").or(Some(v))).and_then(Value::as_str).map(str::trim);
                let has_file_uri = uri.is_some_and(|u| u.starts_with("file://"));
                let artifact_id = data.get("attachment_id").or_else(|| data.get("id")).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
                    .or(part_id.as_deref())
                    .or_else(|| data.get("name").and_then(|v| v.get("value").or(Some(v))).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()))
                    .or_else(|| uri.and_then(filename_from_file_uri));
                if let Some(aid) = artifact_id.filter(|_| has_file_uri || data.contains_key("attachment_id") || data.contains_key("id")) {
                    data.insert("artifact_url".into(), json!(build_artifact_url(&conv_id, aid)));
                }
            }
        }
    }

    for ptr in ["/metadata/data/tool_artifacts", "/tool_artifacts"] {
        if let Some(arr) = part.pointer_mut(ptr).and_then(Value::as_array_mut) {
            for entry in arr { enrich_tool_artifact_entry(entry, &conv_id); }
        }
    }
    if let (Some(run_id), Some(part_id)) = (run_id.as_deref(), part_id.as_deref()) {
        if let Some(bodies) = part.get_mut("bodies").and_then(Value::as_array_mut) {
            for body_ref in bodies {
                if body_ref.str_any(&["field", "content_id"]) != Some("tool_artifacts") { continue; }
                let raw = load_journal_body_text(store, &conv_id, run_id, part_id, "tool_artifacts", body_ref.str_any(&["content_root"]));
                if let Some(enriched) = raw.as_deref().and_then(|t| enrich_tool_artifacts_json(t, &conv_id)) {
                    let byte_len = enriched.len().to_string();
                    if let Some(obj) = body_ref.as_object_mut() {
                        obj.insert("utf8_bytes".into(), json!(byte_len));
                        if obj.contains_key("total_utf8_bytes") { obj.insert("total_utf8_bytes".into(), json!(byte_len)); }
                    }
                }
            }
        }
    }
}

fn parse_u64_flex_val(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn slice_utf8_range(s: &str, offset_bytes: usize, limit_bytes: usize) -> (usize, usize, &str) {
    let total = s.len();
    let mut start = offset_bytes.min(total);
    while start > 0 && !s.is_char_boundary(start) { start -= 1; }
    let mut end = start.saturating_add(limit_bytes).min(total);
    while end > start && !s.is_char_boundary(end) { end -= 1; }
    if end == start && start < total { end = start + s[start..].chars().next().map_or(0, char::len_utf8); }
    (start, end, &s[start..end])
}

fn enrich_paired_journal_range(store: &Store, req_body: &Value, result: &mut Value, fallback_conv_id: Option<&str>) {
    let content_id = ["/content/field", "/content/content_id", "/content/id", "/content_id"]
        .iter().find_map(|p| req_body.pointer(p).and_then(Value::as_str)).filter(|s| !s.trim().is_empty());
    if content_id != Some("tool_artifacts") { return; }
    let identity = req_body.get("snapshot").and_then(|s| s.get("identity").or_else(|| s.pointer("/at/identity")))
        .or_else(|| req_body.get("identity"));
    let Some(conv_id) = identity.and_then(|i| i.str_any(&["conversation_id"])).or_else(|| req_body.str_any(&["conversation_id"]))
        .or(fallback_conv_id).filter(|s| !s.trim().is_empty()) else { return };
    let run_id = identity.and_then(|i| i.str_any(&["run_id"])).or_else(|| req_body.str_any(&["run_id"])).unwrap_or("default");
    let Some(part_id) = req_body.str_non_empty(&["part_id", "partID"]) else { return };
    let content_root = req_body.pointer("/content/content_root").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
    let Some(raw_text) = load_journal_body_text(store, conv_id, run_id, part_id, "tool_artifacts", content_root) else { return };
    let Some(enriched) = enrich_tool_artifacts_json(&raw_text, conv_id) else { return };
    let offset_bytes = req_body.val_any(&["offset_bytes", "offsetBytes"]).and_then(parse_u64_flex_val).unwrap_or(0) as usize;
    let limit_bytes = req_body.u64_any(&["limit_bytes", "limitBytes"]).unwrap_or(32_768).clamp(1, 262_144) as usize;
    let total = enriched.len();
    let (start, end, slice) = slice_utf8_range(&enriched, offset_bytes, limit_bytes);
    *result = json!({
        "offset_bytes": start.to_string(), "next_offset_bytes": end.to_string(),
        "total_utf8_bytes": total.to_string(), "text": slice, "end_of_content": end >= total
    });
}

pub(super) fn is_paired_task_cancellation_body(body: &Value) -> bool {
    let Some(obj) = body.as_object() else { return false };
    obj.str_any(&["taskId", "task_id"]).is_some_and(|s| !s.trim().is_empty())
        || ["hostId", "expected_host_id", "parentRunId", "parent_run_id", "receipt_only", "receiptOnly"].iter().any(|k| obj.contains_key(*k))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_paired_task_cancellation(
    store: &Store, suite: &ModulesSuite, runtime: &ConversationRuntime,
    subagent_manager: Option<&Arc<Mutex<Option<Arc<SubagentManager>>>>>,
    host_id: &str, conv_id: &str, url_task_id: Option<&str>, body: &Value,
) -> (u16, Value) {
    let req_host_id = body.str_non_empty(&["hostId", "expected_host_id"]).unwrap_or(host_id);
    let task_id = url_task_id.filter(|s| !s.trim().is_empty()).or_else(|| body.str_any(&["taskId", "task_id"])).unwrap_or("default");
    let parent_run_id = body.str_or(&["parentRunId", "parent_run_id"], "");
    let receipt_only = body.bool_any(&["receipt_only", "receiptOnly"]).unwrap_or(false);
    if req_host_id != host_id || body.str_any(&["conversationId"]).is_some_and(|id| id != conv_id) || body.str_any(&["taskId"]).is_some_and(|id| id != task_id) {
        return (409, json!({"error": "task_owner_mismatch"}));
    }
    let mut task = match suite.get_record::<Value>("runtime_task", task_id) {
        Ok(Some(task)) => task,
        Ok(None) => match store.get_module_record::<Value>("durable_task", task_id) {
            Ok(Some(mut durable)) => {
                if durable.str_any(&["parent_session_id"]) != Some(conv_id) { return (409, json!({"error": "task_owner_mismatch"})); }
                if !receipt_only {
                    let stopped = subagent_manager.and_then(|s| s.lock().ok().and_then(|g| g.clone()))
                        .is_some_and(|mgr| mgr.stop_or_mark_cancelled(task_id).is_ok());
                    if !stopped && durable.str_or(&["status"], "").eq_ignore_ascii_case("running") {
                        let ts = now_ms();
                        durable["status"] = json!("stopped");
                        durable["cancelling"] = json!(false);
                        durable["active_tool"] = Value::Null;
                        if durable.get("ended_at_ms").is_none_or(Value::is_null) { durable["ended_at_ms"] = json!(ts); }
                        durable["updated_at_ms"] = json!(ts);
                        durable["last_event_summary"] = json!("Stopped");
                        let _ = store.put_module_record("durable_task", task_id, &durable);
                    }
                }
                return (200, json!({
                    "ok": true, "task_id": task_id, "taskId": task_id, "conversation_id": conv_id,
                    "conversationId": conv_id, "status": "stopped", "state": "cancelled",
                    "terminal": true, "stopped": true, "cancelRequested": true
                }));
            }
            Ok(None) => return (404, json!({"error": "task_not_found"})),
            Err(err) => return (500, json!({"error": err.to_string()})),
        },
        Err(err) => return (500, json!({"error": err.to_string()})),
    };
    let owner = task.str_any(&["parent_conversation_id", "owner_session_id", "conversation_id"]);
    let run = task.get("parent_run_id").or_else(|| task.pointer("/parent_invocation/run_id")).and_then(Value::as_str);
    if owner != Some(conv_id) || run.is_some_and(|id| !parent_run_id.is_empty() && id != parent_run_id) {
        return (409, json!({"error": "task_owner_mismatch"}));
    }
    let state = match task.str_any(&["status", "state"]) {
        Some("completed" | "sealed") => "sealed",
        Some("failed" | "error") => "failed",
        Some("cancelled" | "canceled") => "cancelled",
        Some(s @ ("queued" | "running" | "retry_waiting" | "waiting_permission" | "suspended" | "awaiting_reconciliation")) => s,
        _ => return (409, json!({"error": "unknown_task_state"})),
    }.to_owned();
    let terminal = matches!(state.as_str(), "sealed" | "failed" | "cancelled");
    if !receipt_only && !terminal {
        let child = task.str_any(&["child_session_id", "child_conversation_id"]).unwrap_or(task_id);
        if child == conv_id { return (409, json!({"error": "task_owner_mismatch"})); }
        let (child, ts) = (child.to_owned(), now_ms());
        match store.update_module_record("runtime_task", task_id, |row: &mut Value| {
            if *row != task { return false; }
            row["cancel_requested"] = json!(true);
            row["updated_at_ms"] = json!(ts);
            true
        }) {
            Ok(Some(updated)) => task = updated,
            Ok(None) => return (409, json!({"error": "task_changed"})),
            Err(err) => return (500, json!({"error": err.to_string()})),
        }
        if let Err(err) = store.set_kv(&format!("cancel_requested:{child}"), &json!({"cancel_requested": true, "requested_at_ms": ts, "task_id": task_id})) {
            return (500, json!({"error": err.to_string()}));
        }
        runtime.request_cancel(&child);
    }
    (200, json!({
        "hostId": host_id, "conversationId": conv_id, "parentRunId": parent_run_id, "taskId": task_id,
        "cancelRequested": task["cancel_requested"].as_bool().unwrap_or(false),
        "terminal": terminal, "state": state, "applicationPending": false
    }))
}

pub(super) fn is_task_guidance_post(body: &Value, accepts_sse: bool) -> bool {
    if accepts_sse { return false; }
    let Some(obj) = body.as_object() else { return false };
    obj.str_any(&["taskId", "task_id"]).is_some_and(|s| !s.trim().is_empty())
        && ["guidance", "messageId", "message_id", "parentRunId", "parent_run_id"].iter().any(|k| obj.contains_key(*k))
}

pub(super) fn handle_task_guidance_http(store: &Store, host_id: &str, conv_id: &str, body: &Value, receipt_only: bool) -> Value {
    let req_host_id = body.str_non_empty(&["hostId", "expected_host_id"]).unwrap_or(host_id);
    let task_id = body.str_or(&["taskId", "task_id"], "");
    let message_id = body.str_non_empty(&["messageId", "message_id"]).map(ToString::to_string).unwrap_or_else(new_id);
    let parent_run_id = body.str_or(&["parentRunId", "parent_run_id"], "");
    let submitted_at_ms = body.i64_any(&["submittedAtMs", "submitted_at_ms"]).unwrap_or_else(now_ms);
    let content = body.str_or(&["message", "guidance", "content"], "");
    let key = format!("task_guidance_receipt:{task_id}:{message_id}");
    let existing = store.get_kv(&key).ok().flatten();
    let guidance_val = if receipt_only {
        existing.unwrap_or(Value::Null)
    } else if let Some(found) = existing {
        found
    } else {
        let rec = json!({
            "task_id": task_id, "message_id": message_id, "owner_session_id": conv_id,
            "parent_turn_id": parent_run_id, "content": content,
            "submitted_at_ms": submitted_at_ms, "status": "accepted"
        });
        for k in [&key, &format!("task_guidance_receipt:{message_id}"), &format!("task_guidance_receipt:{task_id}")] {
            let _ = store.set_kv(k, &rec);
        }
        rec
    };
    json!({ "hostId": req_host_id, "conversationId": conv_id, "taskId": task_id, "messageId": message_id, "guidance": guidance_val })
}

pub(super) fn handle_remote_submission_reconciliation(
    store: &Store, runtime: &ConversationRuntime, host_id: &str, conv_id: &str, body: &Value,
) -> Value {
    let op = body.str_or(&["operation"], "observe");
    let identity = body.get("identity").cloned().unwrap_or_else(|| json!({}));
    let raw_digest = body.str_or(&["request_digest"], "");
    let sub_id = identity.str_or(&["submission_id"], "default");
    let key = format!("remote_sub_server_receipt:{conv_id}:{sub_id}");

    if !matches!(op, "prepare" | "observe" | "cancel")
        || (!raw_digest.is_empty() && (raw_digest.len() != 64 || !raw_digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))))
    {
        return json!({"error": "invalid_submission_request"});
    }
    if identity["source_host_id"] != host_id || identity["conversation_id"] != conv_id
        || ["submission_id", "client_id", "assistant_message_id", "user_message_id"].iter().any(|k| identity[*k].as_str().is_none_or(|s| s.trim().is_empty()))
    {
        return json!({"error": "submission_identity_mismatch"});
    }
    let existing = match store.get_kv(&key) { Ok(v) => v, Err(e) => return json!({"error": "storage_error", "message": e.to_string()}) };
    let digest = if op == "prepare" {
        sha256_hex(crate::daemon::canonical_json_value(&body["request"]).to_string().as_bytes())
    } else { raw_digest.to_owned() };
    let legacy_prepare = op == "prepare" && existing.as_ref().is_some_and(|saved| {
        saved["request_digest"] == sha256_hex(format!("{conv_id}:{identity}:{}", body["request"]).as_bytes())
    });
    if op == "prepare" && !raw_digest.is_empty() && raw_digest != digest
        && !(legacy_prepare && existing.as_ref().is_some_and(|saved| saved["request_digest"] == raw_digest))
    {
        return json!({"error": "submission_conflict"});
    }
    if let Some(mut saved) = existing {
        if saved["identity"] != identity || (!legacy_prepare && saved["request_digest"] != digest) {
            return json!({"error": "submission_conflict"});
        }
        if op == "cancel" && saved["phase"] == "prepared" {
            saved["phase"] = json!("cancelled");
            if let Err(e) = store.set_kv(&key, &saved) { return json!({"error": "storage_error", "message": e.to_string()}); }
        } else if op == "cancel" && saved["phase"] == "admitted"
            && store.get_kv(&format!("paired_worker:{conv_id}")).ok().flatten().as_ref().and_then(Value::as_str) == Some(sub_id)
        {
            runtime.request_cancel(conv_id);
        }
        return saved;
    }
    if op != "prepare" { return Value::Null; }
    let receipt = json!({"protocol_version": 1, "identity": identity, "request_digest": digest, "phase": "prepared", "admission": null, "rejection_code": null});
    if let Err(e) = store.set_kv(&key, &receipt) { return json!({"error": "storage_error", "message": e.to_string()}); }
    receipt
}

pub(super) fn paired_run_observation(
    store: &Store, host: &str, conv: &str, client: &str,
    expected: Option<&str>, assistant: Option<&str>, runtime: &ConversationRuntime,
) -> Result<Value, String> {
    let get = |key: String| store.get_kv(&key).map_err(|e| e.to_string());
    let latest = get(format!("paired_latest:{conv}:{client}"))?;
    let envelope = |result: Value| json!({"source_host_id": host, "conversation_id": conv, "client_id": client, "result": result});
    let Some(run) = expected.or_else(|| latest.as_ref()?.as_str()) else { return Ok(envelope(Value::Null)) };
    let saved = get(format!("remote_sub_server_receipt:{conv}:{run}"))?.unwrap_or(Value::Null);
    let id = &saved["identity"];
    if id["source_host_id"] != host || id["client_id"] != client || id["conversation_id"] != conv
        || assistant.is_some_and(|v| id["assistant_message_id"] != v) || !saved["admission"].is_object()
    {
        return if expected.is_some() { Err("requested run has no matching admission".into()) } else { Ok(envelope(Value::Null)) };
    }
    let worker_present = runtime.is_conversation_active(conv);
    let paired_worker = if worker_present { get(format!("paired_worker:{conv}"))? } else { None };
    let active = worker_present && paired_worker.as_ref().and_then(Value::as_str) == Some(run);
    let seal = if active { Value::Null } else { get(format!("run_terminal_seal:{conv}:{run}"))?.unwrap_or(Value::Null) };
    let permissions = if active && seal.is_null() { pending_permissions_list(runtime, conv, run, host, client) } else { Vec::new() };
    let (status, worker, recovery) = if !seal.is_null() { ("sealed", "absent", "terminal") }
        else if active { ("running", "running", "observe") }
        else { ("running", "absent", "inconsistent") };
    Ok(envelope(json!({
        "protocol_version": 1, "client_id": client, "conversation_id": conv, "run_id": run,
        "assistant_message_id": id["assistant_message_id"], "status": status,
        "worker": {"state": worker, "generation": null}, "recovery": recovery,
        "permissions": permissions, "can_submit": !seal.is_null() && !worker_present,
        "admission": saved["admission"], "terminal_seal": seal, "context_usage": null, "submission_receipt": saved
    })))
}

pub(super) struct PairedTurnJournal {
    publisher: LiveJournalPublisher,
    pub(super) receipt: Value,
}

impl PairedTurnJournal {
    fn new_internal(run: Value, receipt: Value, source_host_id: String) -> Self {
        Self { publisher: LiveJournalPublisher::new(run, source_host_id, 1, None), receipt }
    }

    pub(super) fn admit(store: &Store, host: &str, conv: &str, body: &Value, user_text: &str) -> Result<Option<Self>, String> {
        let Some(digest) = body["request_digest"].as_str() else { return Ok(None) };
        let run = body["submission_id"].as_str().ok_or("missing submission_id")?;
        let (key, epoch) = (format!("remote_sub_server_receipt:{conv}:{run}"), ensure_source_store_epoch(store));
        let mut frozen = body.clone();
        frozen.as_object_mut().ok_or("invalid submission request")?.remove("request_digest");
        let computed = sha256_hex(crate::daemon::canonical_json_value(&frozen).to_string().as_bytes());
        let (snapshot, receipt) = store.with_write_tx(|tx| {
            let stored = tx.get_kv(&key)?;
            let identity = stored.as_ref().map(|r| r["identity"].clone()).unwrap_or_else(|| json!({
                "source_host_id": body["expected_host_id"], "conversation_id": conv, "client_id": body["client_id"],
                "submission_id": run, "user_message_id": body["user_message_id"], "assistant_message_id": body["assistant_message_id"]
            }));
            if computed != digest && !(stored.is_some() && sha256_hex(format!("{conv}:{identity}:{frozen}").as_bytes()) == digest) {
                return Err(nola_store::StoreError::Other("frozen request differs from submission digest".into()));
            }
            let mut saved = stored.unwrap_or_else(|| json!({"protocol_version": 1, "phase": "prepared", "identity": identity, "request_digest": digest, "admission": null, "rejection_code": null}));
            if saved["phase"] != "prepared" || saved["request_digest"] != digest || identity["source_host_id"] != host
                || identity["conversation_id"] != conv || identity["submission_id"] != run || run.is_empty()
                || identity["client_id"].as_str().is_none_or(str::is_empty)
                || identity["user_message_id"].as_str().is_none_or(str::is_empty)
                || identity["assistant_message_id"].as_str().is_none_or(str::is_empty)
                || identity["assistant_message_id"] == identity["user_message_id"]
                || identity["assistant_message_id"] != body["assistant_message_id"] || identity["user_message_id"] != body["user_message_id"]
                || body["client_id"].as_str().is_some_and(|c| identity["client_id"] != c)
                || body["conversationId"].as_str().is_some_and(|c| c != conv)
                || body["expected_host_id"].as_str().is_some_and(|h| h != host)
            {
                return Err(nola_store::StoreError::Other("submission is already admitted, cancelled, or mismatched".into()));
            }
            let client = identity["client_id"].as_str().unwrap_or_default().to_owned();
            if let Some(command) = body["queued_user_command_id"].as_str() {
                if command != run || identity["user_message_id"] != format!("ui:{run}:user") {
                    return Err(nola_store::StoreError::Other("queued action identity mismatch".into()));
                }
                nola_modules::a2ui::consume_ui_action(tx, &super::paired_ui_queue_key(conv, &client), command, Some(user_text), None)?;
            }
            let assistant = &identity["assistant_message_id"];
            let journal = json!({"source_store_epoch": epoch, "conversation_id": conv, "run_id": run, "assistant_message_id": assistant});
            let created_at = now_ms();
            let snapshot = json!({"created_at_ms": created_at, "conversation_id": conv, "session_id": conv, "run_id": run, "assistant_message_id": assistant, "journal_identity": journal});
            let head = json!({"identity": journal, "sequence": "1", "record_digest": digest});
            let admission_record = json!({
                "sequence": head["sequence"], "identity": journal, "user_message_id": identity["user_message_id"],
                "assistant_message_id": assistant, "user_text": user_text, "created_at_ms": created_at, "record_digest": head["record_digest"]
            });
            saved["admission"] = head.clone();
            saved["phase"] = json!("admitted");
            tx.set_kv(&format!("run_admission_head:{conv}:{run}"), &head)?;
            tx.set_kv(&format!("run_admissions:{conv}:{run}"), &json!([admission_record]))?;
            tx.set_kv(&format!("paired_latest:{conv}:{client}"), &json!(run))?;
            tx.set_kv(&format!("paired_worker:{conv}"), &json!(run))?;
            tx.set_kv(&key, &saved)?;
            Ok((snapshot, saved))
        }).map_err(|e| e.to_string())?;
        Ok(Some(Self::new_internal(snapshot, receipt, host.to_owned())))
    }

    pub(super) fn on_agent_event(&mut self, store: &Store, ev: &AgentEvent) -> Vec<Value> { self.publisher.on_agent_event(store, ev) }
    pub(super) fn publish_ui_surface(&mut self, store: &Store, snap: &nola_modules::a2ui::UiSnapshot) -> Vec<Value> { self.publisher.publish_ui_surface(store, snap) }
    pub(super) fn finish(turn: Option<Self>, store: &Store, status: &str, text: &str, reasoning: &str) { let _ = Self::finish_and_frames(turn, store, status, text, reasoning); }
    pub(super) fn finish_and_frames(turn: Option<Self>, store: &Store, status: &str, text: &str, reasoning: &str) -> Vec<Value> {
        turn.map_or_else(Vec::new, |mut t| t.publisher.finish_and_seal(store, status, text, reasoning, true))
    }
}

pub(super) fn reconcile_orphaned_paired_workers(store: &Store) -> usize {
    let Ok(entries) = store.list_kv_prefix("paired_worker:") else { return 0 };
    let mut reconciled = 0usize;
    for (key, val) in entries {
        let Some(conv_id) = key.strip_prefix("paired_worker:") else { continue };
        let _ = store.delete_kv(&key);
        let Some(run_id) = val.as_str().filter(|s| !s.trim().is_empty()) else { continue };
        if store.get_kv(&format!("run_terminal_seal:{conv_id}:{run_id}")).ok().flatten().is_some_and(|v| !v.is_null()) { continue; }
        let receipt = store.get_kv(&format!("remote_sub_server_receipt:{conv_id}:{run_id}")).ok().flatten().unwrap_or(Value::Null);
        let admission_head = store.get_kv(&format!("run_admission_head:{conv_id}:{run_id}")).ok().flatten().unwrap_or(Value::Null);
        let assistant_id = receipt.pointer("/identity/assistant_message_id").or_else(|| admission_head.pointer("/identity/assistant_message_id"))
            .and_then(Value::as_str).map(ToString::to_string).unwrap_or_else(|| format!("{run_id}:assistant"));
        let journal = admission_head.get("identity").cloned().filter(Value::is_object)
            .unwrap_or_else(|| json!({"conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_id}));
        let created_at = store.get_kv(&format!("run_admissions:{conv_id}:{run_id}")).ok().flatten()
            .and_then(|v| v.as_array().and_then(|a| a.first()).cloned())
            .and_then(|a| a.i64_any(&["created_at_ms"])).unwrap_or_else(now_ms);
        let turn = PairedTurnJournal::new_internal(json!({
            "created_at_ms": created_at, "conversation_id": conv_id, "session_id": conv_id,
            "run_id": run_id, "assistant_message_id": assistant_id, "journal_identity": journal
        }), receipt, String::new());
        PairedTurnJournal::finish(Some(turn), store, "failed", "", "");
        let (msgs, _) = crate::web_api::reconstruct_v2_messages(store, conv_id);
        if msgs.last().and_then(|m| m.str_any(&["role"])) != Some("assistant") {
            let ce = nola_types::CanonicalError::from_code("host_restarted", "Host restarted during generation");
            let _ = store.append_event(conv_id, "turn_failed", json!({
                "type": "turn_failed", "session_id": conv_id, "code": ce.code,
                "message": "Host restarted during generation", "error": "Host restarted during generation",
                "raw_error": "host_restarted", "error_detail": ce, "partial_text_len": 0
            }), 50_000);
        }
        eprintln!("[nola-web] WARN reconciled orphaned paired worker run after host restart: conv={conv_id} run={run_id}");
        reconciled += 1;
    }
    reconciled
}

pub(super) fn percent_encode_path_segment(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { out.push(b as char); }
        else { out.push_str(&format!("%{:02X}", b)); }
    }
    out
}

pub(super) fn extract_resource_raw_bytes(res: &Value) -> Option<Vec<u8>> {
    if let Some(b64) = res.str_non_empty(&["data_base64", "dataBase64", "content_base64", "data"]) {
        if let Ok(bytes) = base64_decode(b64.split_once(',').map_or(b64, |(_, r)| r)) { return Some(bytes); }
    }
    if let Some(data_url) = res.str_non_empty(&["dataUrl", "data_url"]) {
        if let Some((_, b64)) = data_url.split_once(',') {
            if let Ok(bytes) = base64_decode(b64) { return Some(bytes); }
        }
    }
    res.str_any(&["extracted_text", "text", "content"]).filter(|s| !s.is_empty()).map(|t| t.as_bytes().to_vec())
}

pub(super) fn normalize_canonical_resource(conv_id: &str, rid: &str, raw: &Value, include_data: bool) -> Value {
    let display_name: String = raw.str_non_empty(&["displayName", "filename", "name"]).unwrap_or("document.pdf").chars().take(256).collect();
    let mime_type = raw.str_non_empty(&["mimeType", "mime_type"])
        .unwrap_or_else(|| if display_name.to_ascii_lowercase().ends_with(".pdf") { "application/pdf" } else { "application/octet-stream" });
    let raw_bytes = extract_resource_raw_bytes(raw);
    let byte_count = raw.u64_any(&["byteCount", "size_bytes", "size"]).filter(|&n| n > 0)
        .or_else(|| raw_bytes.as_ref().map(|b| b.len() as u64)).unwrap_or(1);
    let sha256 = raw.str_any(&["sha256"]).filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).map(ToString::to_string)
        .unwrap_or_else(|| raw_bytes.as_ref().map_or_else(|| sha256_hex(format!("{conv_id}:{rid}:{display_name}").as_bytes()), |b| sha256_hex(b)));
    let preview_url = format!("/api/chat/conversations/{}/resources/{}", percent_encode_path_segment(conv_id), percent_encode_path_segment(rid));
    let mut obj = raw.as_object().cloned().unwrap_or_default();
    if !include_data {
        for k in ["data_base64", "dataBase64", "content_base64", "dataUrl", "data_url", "data"] { obj.remove(k); }
    }
    for (k, v) in [
        ("id", json!(rid)), ("resourceId", json!(rid)), ("conversationId", json!(conv_id)),
        ("displayName", json!(display_name)), ("mimeType", json!(mime_type)),
        ("byteCount", json!(byte_count)), ("sha256", json!(sha256)), ("previewUrl", json!(preview_url)),
    ] { obj.insert(k.into(), v); }
    Value::Object(obj)
}

pub(super) fn store_conversation_resource_upload(store: &Store, conv_id: &str, body: &Value) -> Result<Value, String> {
    let display_name = body.str_non_empty(&["displayName", "filename", "name"]).unwrap_or("document.pdf");
    let b64 = body.str_any(&["dataBase64", "data_base64", "content_base64", "base64", "data"]).ok_or("missing dataBase64")?;
    let bytes = base64_decode(b64)?;
    if bytes.is_empty() || bytes.len() > 8 * 1024 * 1024 { return Err("resource size must be between 1 byte and 8 MiB".into()); }
    let resource_id = body.str_non_empty(&["resourceId", "resource_id", "id"]).map(ToString::to_string).unwrap_or_else(new_id);
    let mime_type = body.str_non_empty(&["mimeType", "mime_type"]).unwrap_or("application/pdf");
    let ts = now_ms();
    let record = json!({
        "resource_id": resource_id, "resourceId": resource_id, "id": resource_id,
        "conversation_id": conv_id, "conversationId": conv_id, "kind": "pdf",
        "mime_type": mime_type, "mimeType": mime_type, "filename": display_name, "displayName": display_name,
        "size_bytes": bytes.len() as u64, "byteCount": bytes.len() as u64,
        "sha256": sha256_hex(&bytes), "data_base64": base64_encode(&bytes), "created_at_ms": ts, "updated_at_ms": ts
    });
    store.put_module_record("conversation_resource", &format!("{conv_id}:{resource_id}"), &record).map_err(|e| e.to_string())?;
    Ok(normalize_canonical_resource(conv_id, &resource_id, &record, false))
}

pub(super) fn collect_conversation_resources_inner(store: &Store, conv_id: &str, include_data: bool) -> Vec<Value> {
    let (mut resources, mut seen_ids) = (Vec::new(), HashSet::new());
    let mut push = |rid: String, val: &Value| {
        if seen_ids.insert(rid.clone()) { resources.push(normalize_canonical_resource(conv_id, &rid, val, include_data)); }
    };
    if let Ok(module_recs) = store.list_module_records::<Value>("conversation_resource") {
        for (idx, res) in module_recs.into_iter().enumerate() {
            if res.str_any(&["conversation_id", "conversationId"]) != Some(conv_id) { continue; }
            let rid = res.str_non_empty(&["resourceId", "resource_id", "id"]).map(ToString::to_string).unwrap_or_else(|| format!("mod-res-{idx}"));
            push(rid, &res);
        }
    }
    if let Ok(Some(Value::Array(saved))) = store.get_kv(&format!("conv_resources:{conv_id}")) {
        for (idx, res) in saved.into_iter().enumerate() {
            let rid = res.str_non_empty(&["resourceId", "id", "resource_id"]).map(ToString::to_string).unwrap_or_else(|| format!("kv-res-{idx}"));
            push(rid, &res);
        }
    }
    if let Ok(EventPage::Events(events)) = store.events_after(conv_id, 0, 2000) {
        for ev in events {
            for (idx, att) in ev.payload.arr_any(&["attachments"]).into_iter().flatten().enumerate() {
                let rid = att.str_non_empty(&["resourceId", "id", "resource_id"]).map(ToString::to_string).unwrap_or_else(|| format!("res-{}-{idx}", ev.seq));
                let mut entry = att.clone();
                if let Some(obj) = entry.as_object_mut() { obj.entry("seq".to_string()).or_insert_with(|| json!(ev.seq)); }
                push(rid, &entry);
            }
            if let Some(res) = ev.payload.get("resource").filter(|v| v.is_object()) {
                let rid = res.str_non_empty(&["resourceId", "id", "resource_id"]).map(ToString::to_string).unwrap_or_else(|| format!("res-{}", ev.seq));
                push(rid, res);
            }
        }
    }
    resources
}

pub(super) fn collect_conversation_resources_raw(store: &Store, conv_id: &str) -> Vec<Value> { collect_conversation_resources_inner(store, conv_id, true) }
pub(super) fn collect_conversation_resources(store: &Store, conv_id: &str) -> Vec<Value> { collect_conversation_resources_inner(store, conv_id, false) }

pub(super) fn tool_catalog(suite: &Arc<ModulesSuite>, paired: bool) -> Vec<Value> {
    suite.tool_registry().all_specs().into_iter().map(|spec| {
        let s = spec.schema;
        if paired {
            json!({"tool_id": s.name, "route": "agent_host", "schema": {"type": "function", "function": s}})
        } else {
            json!({"name": s.name, "description": s.description, "parameters": s.parameters, "tier": spec.tier, "domain": spec.domain, "read_only": spec.read_only})
        }
    }).collect()
}

struct CachedPlan { manifest: String, client: String, session: String, paired: bool, expires: i64, value: Value }

#[derive(Default)]
pub(super) struct ToolPlans(Mutex<VecDeque<CachedPlan>>);

impl ToolPlans {
    pub(super) fn resolve(&self, suite: &Arc<ModulesSuite>, host: &str, body: &Value, read: bool) -> Value {
        const TTL_SECONDS: i64 = 300;
        let paired = has_expected_host_id(body);
        let field = |keys: &[&str]| body.str_any(keys).or_else(|| body.get("reference")?.str_any(keys)).filter(|s| !s.trim().is_empty());
        let client = field(&["client_id", "clientId"]).unwrap_or("nola-client");
        let session = field(&["session_id", "sessionId", "conversation_id"]).unwrap_or("default-session");
        if let Some(id) = field(&["manifest_id", "manifestId"]).filter(|_| read) {
            if let Some(plan) = self.0.lock().unwrap().iter().find(|p| p.manifest == id && p.paired == paired && p.client == client && p.session == session && p.expires > now_ms()) {
                return plan.value.clone();
            }
        }
        let (tools, manifest, issued) = (tool_catalog(suite, paired), new_id(), now_ms());
        let expires = issued.saturating_add(TTL_SECONDS * 1000);
        let value = if paired {
            let revision = sha256_hex(&serde_json::to_vec(&tools).expect("JSON tool schemas"));
            json!({
                "schema_version": 1,
                "reference": {"manifest_id": manifest, "host_id": host, "client_id": client, "session_id": session, "catalog_revision": revision},
                "issued_at_ms": issued, "expires_at_ms": expires, "tools": tools
            })
        } else {
            json!({"manifest_id": manifest, "catalog_revision": 1, "ttl_seconds": TTL_SECONDS, "tools": tools})
        };
        let mut plans = self.0.lock().unwrap();
        plans.retain(|p| p.expires > issued);
        if plans.len() >= 128 { plans.pop_front(); }
        plans.push_back(CachedPlan { manifest, client: client.into(), session: session.into(), paired, expires, value: value.clone() });
        value
    }
}

pub(super) fn parse_permission_resolution(body: &Value) -> Option<(bool, &'static str)> {
    if ["instruction", "intervention"].iter().any(|k| body.get(*k).is_some() || body.get("resolution").and_then(|r| r.get(*k)).is_some())
        || body.pointer("/resolution/type").and_then(Value::as_str) == Some("intervention")
    {
        return None;
    }
    if let Some(decision) = body.pointer("/resolution/decision").or_else(|| body.get("decision")).and_then(Value::as_str) {
        return match decision.trim().to_ascii_lowercase().as_str() {
            "allow_once" | "approve_once" => Some((true, "once")),
            "allow_conversation" | "allow_session" => Some((true, "session")),
            "allow_always" => Some((true, "always")),
            "deny" | "reject" => Some((false, "once")),
            _ => None,
        };
    }
    let allow = body.bool_any(&["allow", "approved"])?;
    let scope = match body.str_any(&["scope"]).map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("always" | "allow_always") => "always",
        Some("session" | "conversation") => "session",
        Some("once") | None => "once",
        _ => return None,
    };
    Some((allow, scope))
}
