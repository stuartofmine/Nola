// SPDX-License-Identifier: Apache-2.0
//! Activity timeline projection, goal projection, and conversation task SSE streaming.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use nola_engine::{is_plan_mode, load_session_todos};
use nola_modules::ModulesSuite;
use nola_store::{EventPage, Store};
use nola_types::now_ms;
use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};

use crate::web_api::{ms_to_rfc3339, reconstruct_v2_messages};

use super::auth::encode_sse_frame;
use super::interactions::{ChannelReader, PendingInteractions};

pub(super) fn build_goal_projection(store: &Store, conv_id: &str, goal: &Value) -> Value {
    let applied_operations = store
        .get_kv(&format!("conv_goal_ops:{conv_id}"))
        .ok()
        .flatten()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    if let Some(obj) = goal.as_object() {
        let id = obj
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if !id.is_empty() {
            let objective = obj
                .get("objective")
                .or_else(|| obj.get("description"))
                .or_else(|| obj.get("title"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let status = obj
                .get("controlState")
                .or_else(|| obj.get("status"))
                .and_then(|v| v.as_str())
                .unwrap_or("pending")
                .to_ascii_lowercase();
            let control_token = obj
                .get("control_token")
                .and_then(|v| v.as_str())
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            let constraints = obj
                .get("constraints")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            let next_wake = obj
                .get("next_wake_at_epoch_ms")
                .and_then(|v| v.as_i64())
                .map(|w| json!(w))
                .unwrap_or(Value::Null);
            let is_terminal = matches!(status.as_str(), "completed" | "cancelled" | "failed");
            let can_pause = !is_terminal && status != "paused";
            let can_resume = status == "paused";
            let can_cancel = !is_terminal;
            return json!({
                "active": {
                    "id": id,
                    "objective": objective,
                    "constraints": constraints,
                    "status": status,
                    "next_wake_at_epoch_ms": next_wake,
                    "requirements": {},
                    "work": { "entries": [] }
                },
                "control_token": control_token,
                "can_pause": can_pause,
                "can_resume": can_resume,
                "can_cancel": can_cancel,
                "applied_operations": applied_operations
            });
        }
    }
    json!({
        "active": Value::Null,
        "control_token": Value::Null,
        "can_pause": false,
        "can_resume": false,
        "can_cancel": false,
        "applied_operations": applied_operations
    })
}

pub(super) fn parse_message_boundary(
    body: &Value,
) -> Result<Option<nola_store::HistoryBoundary<'_>>, &'static str> {
    if let Some(value) = ["fromSeq", "from_seq", "upToSeq", "up_to_seq"]
        .iter()
        .find_map(|key| body.get(*key))
    {
        return value
            .as_i64()
            .filter(|seq| *seq > 0)
            .map(nola_store::HistoryBoundary::Sequence)
            .map(Some)
            .ok_or("invalid_message_sequence");
    }
    let Some(value) = ["fromMessageId", "messageId", "message_id"]
        .iter()
        .find_map(|key| body.get(*key))
    else {
        return Ok(None);
    };
    let id = value.as_str().ok_or("invalid_message_id")?;
    if id.is_empty() {
        return Ok(None);
    }
    Ok(Some(nola_store::HistoryBoundary::Message(id)))
}

/// Text for an active turn comes only from that turn or the first queued interaction.
fn active_activity_text(
    pending: &PendingInteractions,
    conversation_id: &str,
    is_running: bool,
) -> Option<(String, bool)> {
    use nola_engine::PendingInteractionView;
    let first = pending.runtime.interactions().pending_for_conversation(conversation_id)
        .into_iter().next();
    if let Some(interaction) = first {
        let prompt = match interaction {
            PendingInteractionView::UserQuestion { question, .. } => question,
            PendingInteractionView::Approval { reason, tool_name, .. } => {
                if reason.is_empty() { tool_name } else { reason }
            }
            PendingInteractionView::DeviceTool { tool_name, .. } => tool_name,
        };
        return Some((prompt, true));
    }
    is_running.then(|| {
        let text = pending.runtime.snapshot(conversation_id).live_turn
            .map(|turn| turn.text).unwrap_or_default();
        (text, false)
    })
}

pub(super) fn build_activity_page(
    store: &Store,
    suite: &ModulesSuite,
    active_cancels: &Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    pending: &Arc<PendingInteractions>,
    body: &Value,
) -> Value {
    let source_filter = body
        .get("source")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let needs_response_only = body
        .get("needs_response")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let query_filter = body
        .get("query")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let limit = body
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(40)
        .clamp(1, 200) as usize;
    let cursor_ts = body
        .pointer("/cursor/created_at_ms")
        .and_then(|v| v.as_i64());
    let cursor_run_id = body
        .pointer("/cursor/run_id")
        .and_then(|v| v.as_str())
        .map(ToString::to_string);

    let active_ids: HashSet<String> = active_cancels.lock().unwrap().keys().cloned().collect();
    let mut all_entries: Vec<(i64, String, Value)> = Vec::new();

    if source_filter.is_none()
        || source_filter == Some("conversation")
        || source_filter == Some("agent")
    {
        for sess in store.list_sessions(200).unwrap_or_default() {
            let is_auto = sess.id.starts_with("auto-") || sess.id.starts_with("auto_");
            let src = if is_auto {
                "automation"
            } else {
                "conversation"
            };
            if let Some(f) = source_filter {
                if f != src && !(f == "agent" && src == "conversation") {
                    continue;
                }
            }
            let is_running = active_ids.contains(&sess.id);
            let active_text = active_activity_text(pending, &sess.id, is_running);
            let needs_resp = active_text.as_ref().is_some_and(|(_, waiting)| *waiting);
            if needs_response_only && !needs_resp {
                continue;
            }
            let (messages, events) = reconstruct_v2_messages(store, &sess.id);
            let last_assistant = messages
                .iter()
                .rev()
                .find(|m| m.get("role").and_then(|v| v.as_str()) == Some("assistant"));
            let last_ev = events.last();
            let last_seq = last_ev
                .and_then(|e| e.get("seq").and_then(|v| v.as_i64()))
                .unwrap_or(0);
            let created_ms = last_ev
                .and_then(|e| e.get("created_at_ms").and_then(|v| v.as_i64()))
                .unwrap_or(sess.updated_at_ms);
            let run_id = format!("run-{}-{last_seq}", sess.id);
            let persisted = last_assistant.filter(|_| active_text.is_none());
            let assistant_msg_id = persisted
                .and_then(|m| m.get("id").and_then(|v| v.as_str()))
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("msg-{last_seq}"));
            let summary: String = active_text.as_ref().map(|(text, _)| text.as_str())
                .or_else(|| persisted.and_then(|m| m.get("content").and_then(|v| v.as_str())))
                .unwrap_or("")
                .chars()
                .take(240)
                .collect();
            let status = if needs_resp {
                "waiting_for_input"
            } else if is_running {
                "running"
            } else if last_assistant.is_some() {
                "completed"
            } else {
                "idle"
            };
            if !query_filter.is_empty() {
                let hay = format!("{} {}", sess.title, summary).to_ascii_lowercase();
                if !hay.contains(&query_filter) {
                    continue;
                }
            }
            let entry = json!({
                "id": run_id,
                "conversation_id": sess.id,
                "conversationId": sess.id,
                "run_id": run_id,
                "assistant_message_id": assistant_msg_id,
                "source": src,
                "kind": src,
                "title": sess.title,
                "summary": summary,
                "created_at_ms": created_ms,
                "timestamp": ms_to_rfc3339(created_ms),
                "completed_at_ms": if is_running || needs_resp { Value::Null } else { json!(created_ms) },
                "status": status,
                "needs_response": needs_resp,
                "is_current": is_running || needs_resp
            });
            all_entries.push((created_ms, run_id, entry));
        }
    }

    if source_filter.is_none() || source_filter == Some("automation") {
        for rec in suite
            .list_records::<Value>("automation_result")
            .unwrap_or_default()
        {
            if needs_response_only {
                continue;
            }
            let rid = rec
                .get("runId")
                .or_else(|| rec.get("resultId"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if rid.is_empty() {
                continue;
            }
            let conv_id = rec
                .get("conversationId")
                .and_then(|v| v.as_str())
                .unwrap_or(&rid)
                .to_string();
            let title = rec
                .get("sourceName")
                .and_then(|v| v.as_str())
                .unwrap_or("Automation")
                .to_string();
            let summary = rec
                .get("previewText")
                .or_else(|| rec.get("llmSummaryText"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !query_filter.is_empty() {
                let hay = format!("{title} {summary}").to_ascii_lowercase();
                if !hay.contains(&query_filter) {
                    continue;
                }
            }
            let created_ms = rec
                .get("createdAt")
                .and_then(|v| v.as_str())
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp_millis())
                .unwrap_or_else(now_ms);
            let status = rec
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("answered");
            let entry = json!({
                "id": rid,
                "conversation_id": conv_id,
                "conversationId": conv_id,
                "run_id": rid,
                "assistant_message_id": format!("auto-{rid}"),
                "source": "automation",
                "kind": "automation",
                "title": title,
                "summary": summary,
                "created_at_ms": created_ms,
                "timestamp": ms_to_rfc3339(created_ms),
                "completed_at_ms": created_ms,
                "status": status,
                "needs_response": false,
                "is_current": false
            });
            all_entries.push((created_ms, rid, entry));
        }
    }

    all_entries.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    if let (Some(c_ts), Some(c_rid)) = (cursor_ts, cursor_run_id) {
        all_entries.retain(|(ts, rid, _)| (*ts, rid.as_str()) < (c_ts, c_rid.as_str()));
    }

    let has_more = all_entries.len() > limit;
    let page_slice: Vec<Value> = all_entries
        .into_iter()
        .take(limit)
        .map(|(_, _, v)| v)
        .collect();
    let next_cursor = if has_more {
        page_slice.last().map(|last| {
            json!({
                "created_at_ms": last["created_at_ms"],
                "run_id": last["run_id"]
            })
        })
    } else {
        None
    };

    json!({
        "entries": page_slice,
        "next_cursor": next_cursor,
        "items": page_slice,
        "hasMore": has_more
    })
}

pub(super) fn build_activity_detail(
    store: &Store,
    suite: &ModulesSuite,
    active_cancels: &Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    pending: &Arc<PendingInteractions>,
    host_id: &str,
    body: &Value,
) -> Value {
    let conv_id = body
        .get("conversation_id")
        .or_else(|| body.get("conversationId"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let run_id = body
        .get("run_id")
        .or_else(|| body.get("runId"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let assistant_msg_id = body
        .get("assistant_message_id")
        .or_else(|| body.get("assistantMessageId"))
        .and_then(|v| v.as_str())
        .unwrap_or("");

    if let Ok(Some(sess)) = store.get_session(conv_id) {
        let (messages, events) = reconstruct_v2_messages(store, conv_id);
        let last_seq = events.last().and_then(|e| e.get("seq")?.as_i64()).unwrap_or(0);
        let named_assistant = messages.iter().rev().find(|m| {
            m.get("role").and_then(Value::as_str) == Some("assistant")
                && m.get("id").and_then(Value::as_str) == Some(assistant_msg_id)
        });
        let historical = named_assistant.is_some() && !run_id.is_empty()
            && run_id != format!("run-{conv_id}-{last_seq}");
        let is_running = !historical && active_cancels.lock().unwrap().contains_key(conv_id);
        let active_text = if historical { None } else { active_activity_text(pending, conv_id, is_running) };
        let needs_resp = active_text.as_ref().is_some_and(|(_, waiting)| *waiting);
        let persisted = named_assistant.or_else(|| {
            messages.iter().rev().find(|m| m.get("role").and_then(Value::as_str) == Some("assistant"))
        }).filter(|_| active_text.is_none());
        let result_text = active_text.map(|(text, _)| text)
            .or_else(|| persisted.and_then(|m| m.get("content")?.as_str()).map(str::to_owned));
        let explanation = persisted
            .and_then(|m| m.get("reasoning").and_then(|v| v.as_str()))
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let entry = json!({
            "conversation_id": conv_id,
            "run_id": if run_id.is_empty() { format!("run-{conv_id}") } else { run_id.to_string() },
            "assistant_message_id": if assistant_msg_id.is_empty() { "msg-0" } else { assistant_msg_id },
            "source": "conversation",
            "title": sess.title,
            "created_at_ms": sess.updated_at_ms,
            "completed_at_ms": if is_running || needs_resp { Value::Null } else { json!(sess.updated_at_ms) },
            "status": if needs_resp { "waiting_for_input" } else if is_running { "running" } else { "completed" },
            "needs_response": needs_resp,
            "is_current": is_running || needs_resp
        });
        return json!({
            "entry": entry,
            "explanation": explanation,
            "result_text": result_text,
            "result_has_more": false,
            "source_conversation_id": conv_id,
            "review_in_source": needs_resp,
            "execution_host_id": host_id,
            "context_scope": "conversation"
        });
    }

    if let Some(rec) = suite
        .list_records::<Value>("automation_result")
        .unwrap_or_default()
        .into_iter()
        .find(|r| {
            r.get("runId").and_then(|v| v.as_str()) == Some(run_id)
                || r.get("conversationId").and_then(|v| v.as_str()) == Some(conv_id)
        })
    {
        let created_ms = rec
            .get("createdAt")
            .and_then(|v| v.as_str())
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|dt| dt.timestamp_millis())
            .unwrap_or_else(now_ms);
        let entry = json!({
            "conversation_id": conv_id,
            "run_id": run_id,
            "assistant_message_id": assistant_msg_id,
            "source": "automation",
            "title": rec.get("sourceName").and_then(|v| v.as_str()).unwrap_or("Automation"),
            "created_at_ms": created_ms,
            "completed_at_ms": created_ms,
            "status": rec.get("status").and_then(|v| v.as_str()).unwrap_or("answered"),
            "needs_response": false,
            "is_current": false
        });
        return json!({
            "entry": entry,
            "explanation": Value::Null,
            "result_text": rec.get("llmSummaryText").cloned().unwrap_or(Value::Null),
            "result_has_more": false,
            "source_conversation_id": conv_id,
            "review_in_source": false,
            "execution_host_id": host_id,
            "context_scope": "task"
        });
    }

    Value::Null
}

/// Build the unified task projection item list for `conv_id`, combining:
/// 1. `durable_task` background subagent records matching `parent_session_id == conv_id`
///    (sorted running-first, then most-recent `updated_at_ms` descending) with full metadata.
/// 2. Session todos (`load_session_todos`) tagged with `kind: "todo"`.
pub(crate) fn build_conversation_task_projection_items(store: &Store, conv_id: &str) -> Vec<Value> {
    let mut subagent_items: Vec<(bool, i64, String, Value)> = Vec::new();
    if let Ok(durable_tasks) = store.list_module_records::<Value>("durable_task") {
        for rec in durable_tasks {
            let parent = rec
                .get("parent_session_id")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            if parent != conv_id {
                continue;
            }
            let tid = rec
                .get("task_id")
                .or_else(|| rec.get("id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .unwrap_or("");
            if tid.is_empty() {
                continue;
            }
            let role = rec
                .get("role")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("subagent");
            let title = rec
                .get("title")
                .or_else(|| rec.get("role"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(tid);
            let status = rec
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("running")
                .trim()
                .to_ascii_lowercase();
            let summary = rec
                .get("last_event_summary")
                .or_else(|| rec.get("output_summary"))
                .or_else(|| rec.get("error"))
                .or_else(|| rec.get("output"))
                .or_else(|| rec.get("prompt_summary"))
                .or_else(|| rec.get("prompt"))
                .and_then(|v| v.as_str())
                .map(|s| s.chars().take(240).collect::<String>())
                .unwrap_or_default();
            let active_tool = rec.get("active_tool").cloned().unwrap_or(Value::Null);
            let steps = rec.get("steps").and_then(|v| v.as_u64()).unwrap_or(0);
            let parent_task_id = rec.get("parent_task_id").cloned().unwrap_or(Value::Null);
            let child_session_id = rec
                .get("session_id")
                .or_else(|| rec.get("child_session_id"))
                .cloned()
                .unwrap_or(Value::Null);
            let worktree_path = rec.get("worktree_path").cloned().unwrap_or(Value::Null);
            let branch = rec.get("branch").cloned().unwrap_or(Value::Null);
            let updated_at_ms = rec
                .get("updated_at_ms")
                .or_else(|| rec.get("ended_at_ms"))
                .or_else(|| rec.get("started_at_ms"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            let is_running = status == "running";
            let item = json!({
                "id": tid,
                "title": title,
                "role": role,
                "agent": role,
                "status": status,
                "summary": summary,
                "kind": "subagent",
                "active_tool": active_tool,
                "steps": steps,
                "parent_task_id": parent_task_id,
                "child_session_id": child_session_id,
                "worktree_path": worktree_path,
                "branch": branch,
                "updated_at_ms": updated_at_ms
            });
            subagent_items.push((is_running, updated_at_ms, tid.to_string(), item));
        }
    }
    subagent_items.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut tasks: Vec<Value> = subagent_items.into_iter().map(|(_, _, _, v)| v).collect();
    let todos = load_session_todos(store, conv_id);
    for (idx, t) in todos.as_array().into_iter().flatten().enumerate() {
        tasks.push(json!({
            "id": t.get("id").and_then(|v| v.as_str()).map(ToString::to_string).unwrap_or_else(|| format!("task-{idx}")),
            "title": t.get("content").or_else(|| t.get("title")).and_then(|v| v.as_str()).unwrap_or("Task"),
            "status": t.get("status").and_then(|v| v.as_str()).unwrap_or("pending"),
            "kind": "todo"
        }));
    }
    tasks
}

// The published array contains read-only summaries, including todos and durable
// tasks whose parent turn was never recorded. It is not an actionable handle map.
pub(super) fn task_list_frame(conv_id: &str, cursor: i64, revision: i64, tasks: &[Value], todos: &Value) -> Value {
    json!({
        "type": "task_projection", "conversationId": conv_id, "conversation_id": conv_id,
        "cursor": cursor, "tasks": tasks, "todos": todos,
        "taskProjection": {
            "format": "task_list_v1", "session_id": conv_id, "revision": revision, "tasks": tasks
        }
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stream_conversation_task_events(
    req: Request,
    store: Store,
    conv_id: String,
    after_cursor: i64,
    oneshot: bool,
    timeout_ms: Option<u64>,
    emit_task_projection: bool,
    crypto_tok: Option<String>,
) {
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_for_reader = Arc::clone(&cancel);
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    std::thread::Builder::new()
        .name(format!("nola-task-sse-{}", conv_id.chars().take(8).collect::<String>()))
        .spawn(move || {
            let mut cursor = after_cursor.max(0);
            let deadline = timeout_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
            // Emit initial snapshot of current goal + todos/tasks so newly attached clients hydrate immediately.
            let goal = super::helpers::current_conversation_goal(&store, &conv_id).unwrap_or(Value::Null);
            let todos = load_session_todos(&store, &conv_id);
            let tasks = build_conversation_task_projection_items(&store, &conv_id);
            let mut last_tasks = tasks;
            let mut projection_rev = cursor.max(1);
            let initial_frame = if emit_task_projection {
                task_list_frame(&conv_id, cursor, projection_rev, &last_tasks, &todos)
            } else {
                json!({
                    "type": "task_snapshot",
                    "conversationId": conv_id,
                    "conversation_id": conv_id,
                    "cursor": cursor,
                    "goal": goal,
                    "tasks": last_tasks,
                    "todos": todos,
                    "plan_mode": is_plan_mode(&store, &conv_id)
                })
            };
            if tx
                .send(encode_sse_frame(&initial_frame, crypto_tok.as_deref()))
                .is_err()
            {
                return;
            }

            let mut last_ping = Instant::now();
            let mut last_durable_poll = Instant::now();
            let mut last_session_check = Instant::now();
            let mut idle_poll_ms: u64 = 50;
            loop {
                if cancel.load(Ordering::SeqCst) {
                    break;
                }
                let mut had_activity = false;
                if last_session_check.elapsed() >= Duration::from_secs(2) {
                    last_session_check = Instant::now();
                    if matches!(store.get_session(&conv_id), Ok(None)) {
                        let frame = json!({"type": "conversation_removed", "conversationId": conv_id, "cursor": cursor});
                        let _ = tx.send(encode_sse_frame(&frame, crypto_tok.as_deref()));
                        let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                        break;
                    }
                }
                let page = store.events_after(&conv_id, cursor, 100);
                if let Ok(EventPage::ResyncRequired { latest_seq, .. }) = &page {
                    had_activity = true;
                    cursor = *latest_seq;
                    last_tasks = build_conversation_task_projection_items(&store, &conv_id);
                    projection_rev = projection_rev.saturating_add(1).max(cursor);
                    let todos = load_session_todos(&store, &conv_id);
                    let frame = task_list_frame(&conv_id, cursor, projection_rev, &last_tasks, &todos);
                    if tx.send(encode_sse_frame(&frame, crypto_tok.as_deref())).is_err() {
                        return;
                    }
                }
                if let Ok(EventPage::Events(events)) = page {
                    if !events.is_empty() {
                        had_activity = true;
                    }
                    for ev in events {
                        cursor = ev.seq;
                        let is_task_event = ev.kind.starts_with("goal_")
                            || ev.kind.starts_with("subagent_")
                            || ev.kind.starts_with("task_")
                            || ev.kind.starts_with("tool_")
                            || ev.kind.starts_with("plan_")
                            || ev.kind.starts_with("device_tool_");
                        if is_task_event {
                            let frame = if emit_task_projection {
                                let fresh_todos = load_session_todos(&store, &conv_id);
                                let fresh_tasks =
                                    build_conversation_task_projection_items(&store, &conv_id);
                                last_tasks = fresh_tasks;
                                projection_rev = projection_rev.saturating_add(1).max(ev.seq);
                                task_list_frame(&conv_id, cursor, projection_rev, &last_tasks, &fresh_todos)
                            } else {
                                json!({
                                    "type": "task_event",
                                    "id": ev.seq,
                                    "seq": ev.seq,
                                    "cursor": ev.seq,
                                    "kind": ev.kind,
                                    "conversationId": conv_id,
                                    "conversation_id": conv_id,
                                    "created_at_ms": ev.created_at_ms,
                                    "payload": ev.payload
                                })
                            };
                            if tx
                                .send(encode_sse_frame(&frame, crypto_tok.as_deref()))
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                if oneshot || deadline.is_some_and(|d| Instant::now() >= d) {
                    let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                    break;
                }
                // Poll durable subagent task state every ~2s so background
                // subagent progress/status updates push even when the parent turn is idle.
                if last_durable_poll.elapsed() >= Duration::from_secs(2) {
                    last_durable_poll = Instant::now();
                    let fresh_tasks = build_conversation_task_projection_items(&store, &conv_id);
                    if fresh_tasks != last_tasks {
                        had_activity = true;
                        last_tasks = fresh_tasks;
                        projection_rev = projection_rev.saturating_add(1);
                        let fresh_todos = load_session_todos(&store, &conv_id);
                        let frame = task_list_frame(&conv_id, cursor, projection_rev, &last_tasks, &fresh_todos);
                        if tx
                            .send(encode_sse_frame(&frame, crypto_tok.as_deref()))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
                if last_ping.elapsed() >= Duration::from_secs(15) {
                    last_ping = Instant::now();
                    if tx.send(b": keepalive\n\n".to_vec()).is_err() {
                        break;
                    }
                }
                if had_activity {
                    idle_poll_ms = 50;
                } else {
                    idle_poll_ms = match idle_poll_ms {
                        0..=50 => 100,
                        51..=100 => 200,
                        101..=200 => 350,
                        _ => 500,
                    };
                }
                let mut sleep_dur = Duration::from_millis(idle_poll_ms);
                if let Some(d) = deadline {
                    let rem = d.saturating_duration_since(Instant::now());
                    if rem < sleep_dur {
                        sleep_dur = rem;
                    }
                }
                if !sleep_dur.is_zero() {
                    std::thread::sleep(sleep_dur);
                }
            }
        })
        .ok();

    let headers = vec![
        Header::from_bytes(
            &b"Content-Type"[..],
            &b"text/event-stream; charset=utf-8"[..],
        )
        .unwrap(),
        Header::from_bytes(&b"Cache-Control"[..], &b"no-cache"[..]).unwrap(),
        Header::from_bytes(&b"X-Accel-Buffering"[..], &b"no"[..]).unwrap(),
    ];
    let resp = Response::new(
        StatusCode(200),
        headers,
        ChannelReader::with_cancel(rx, cancel_for_reader),
        None,
        None,
    );
    let _ = req.respond(resp);
}
