// SPDX-License-Identifier: Apache-2.0
//! Activity timeline projection, goal projection, and conversation task SSE streaming.

use crate::json_args::{JsonValueExt};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use nola_engine::{is_plan_mode, load_session_todos};
use nola_store::{EventPage, Store};
use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};


use super::auth::encode_sse_frame;
use super::interactions::ChannelReader;

pub(super) fn build_goal_projection(store: &Store, conv_id: &str, goal: &Value) -> Value {
    let applied_operations = store
        .get_kv(&format!("conv_goal_ops:{conv_id}"))
        .ok()
        .flatten()
        .filter(|v| v.is_object())
        .unwrap_or_else(|| json!({}));
    if let Some(obj) = goal.as_object() {
        let id = obj.str_any(&["id"])
            .unwrap_or("")
            .trim()
            .to_string();
        if !id.is_empty() {
            let objective = obj.str_any(&["objective", "description", "title"])
                .unwrap_or("")
                .to_string();
            let status = obj.str_any(&["controlState", "status"])
                .unwrap_or("pending")
                .to_ascii_lowercase();
            let control_token = obj.str_any(&["control_token"])
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            let constraints = obj.arr_any(&["constraints"])
                .cloned()
                .unwrap_or_default();
            let next_wake = obj.i64_any(&["next_wake_at_epoch_ms"])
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

pub(crate) fn parse_message_boundary(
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

/// Build the unified task projection item list for `conv_id`, combining:
/// 1. `durable_task` background subagent records matching `parent_session_id == conv_id`
///    (sorted running-first, then most-recent `updated_at_ms` descending) with full metadata.
/// 2. Session todos (`load_session_todos`) tagged with `kind: "todo"`.
pub(crate) fn build_conversation_task_projection_items(store: &Store, conv_id: &str) -> Vec<Value> {
    let mut tasks: Vec<Value> = crate::runtime_state::load_conversation_background_tasks(store, conv_id)
        .into_iter()
        .map(|task| {
            json!({
                "id": task.id,
                "title": task.title,
                "role": task.role,
                "agent": task.role,
                "status": task.status,
                "summary": task.summary.unwrap_or_default(),
                "kind": task.kind,
                "active_tool": task.active_tool,
                "steps": task.steps,
                "parent_task_id": task.parent_task_id,
                "child_session_id": task.child_session_id,
                "worktree_path": task.worktree_path,
                "branch": task.branch,
                "execution_backend": task.execution_backend,
                "resolved_model": task.resolved_model,
                "reasoning_effort": task.reasoning_effort,
                "updated_at_ms": task.updated_at_ms
            })
        })
        .collect();
    let todos = load_session_todos(store, conv_id);
    for (idx, t) in todos.as_array().into_iter().flatten().enumerate() {
        tasks.push(json!({
            "id": t.str_any(&["id"]).map(ToString::to_string).unwrap_or_else(|| format!("task-{idx}")),
            "title": t.str_any(&["content", "title"]).unwrap_or("Task"),
            "status": t.str_any(&["status"]).unwrap_or("pending"),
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
