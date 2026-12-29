// SPDX-License-Identifier: AGPL-3.0-only
//! Activity timeline projection and conversation task SSE streaming.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use nola_engine::is_plan_mode;
use nola_store::{EventPage, Store};
use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};


use super::auth::encode_sse_frame;
use super::interactions::ChannelReader;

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
    requested_id: String,
    after_cursor: i64,
    oneshot: bool,
    timeout_ms: Option<u64>,
    emit_task_projection: bool,
    locale: Option<crate::tui::i18n::TuiLocale>,
    crypto_tok: Option<String>,
) {
    // Canonical SQLite scope for reads. Paired clients expect the projection
    // owner to retain the UUID spelling used for this subscription.
    let conv_id = crate::runtime_state::resolve_canonical_session_id(&store, &requested_id);
    let wire_id = if emit_task_projection { requested_id } else { conv_id.clone() };
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_for_reader = Arc::clone(&cancel);
    // A slow or backgrounded consumer must not queue unlimited copies of
    // the task list. The sender never holds a database lock while writing.
    let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(2);
    let initial = match crate::runtime_state::conversation_task_list(&store, &conv_id, locale) {
        Ok(value) => value,
        Err(_) => {
            let _ = req.respond(Response::from_string(r#"{"error":"storage_error"}"#).with_status_code(StatusCode(500)));
            return;
        }
    };
    let producer = std::thread::Builder::new()
        .name(format!("nola-task-sse-{}", conv_id.chars().take(8).collect::<String>()))
        .spawn(move || {
            let deadline = timeout_ms.map(|ms| Instant::now() + Duration::from_millis(ms));
            let mut last = initial;
            let mut cursor = after_cursor.max(0);
            if emit_task_projection {
                cursor = cursor.max(last.cursor);
            }
            let mut revision = cursor.max(1);
            let send = |value: Value| tx.send(encode_sse_frame(&value, crypto_tok.as_deref())).is_ok();
            let initial_frame = if emit_task_projection {
                task_list_frame(&wire_id, cursor, revision, &last.tasks, &last.todos)
            } else {
                json!({
                    "type": "task_snapshot", "conversationId": conv_id, "conversation_id": conv_id,
                    "cursor": cursor, "tasks": last.tasks, "todos": last.todos,
                    "goal": super::helpers::current_conversation_goal(&store, &conv_id).unwrap_or(Value::Null),
                    "plan_mode": is_plan_mode(&store, &conv_id)
                })
            };
            if !send(initial_frame) { return; }

            let mut last_durable_poll = Instant::now();
            let mut last_session_check = Instant::now();
            let mut idle_poll_ms: u64 = 50;
            while !cancel.load(Ordering::Relaxed) {
                if last_session_check.elapsed() >= Duration::from_secs(2) {
                    last_session_check = Instant::now();
                    if matches!(store.get_session(&conv_id), Ok(None)) {
                        let _ = send(json!({"type": "conversation_removed", "conversationId": wire_id, "cursor": cursor}));
                        let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                        break;
                    }
                }

                let mut had_activity = false;
                let mut resync = false;
                if emit_task_projection {
                    // A projection is a complete current snapshot, even when
                    // reconnecting from zero. Never decode historical media or
                    // send an identical current list for each old tool event.
                    had_activity = store.latest_event_sequence(&conv_id).is_ok_and(|seq| seq != last.cursor);
                } else {
                    // Raw Web subscribers still receive each ordered delta.
                    match store.events_after(&conv_id, cursor, 100) {
                        Ok(EventPage::ResyncRequired { .. }) => resync = true,
                        Ok(EventPage::Events(events)) => {
                            had_activity = !events.is_empty();
                            for ev in events {
                                cursor = ev.seq;
                                let is_task_event = ["goal_", "subagent_", "task_", "tool_", "plan_", "device_tool_"]
                                    .iter().any(|prefix| ev.kind.starts_with(prefix));
                                if is_task_event && !send(json!({
                                    "type": "task_event", "id": ev.seq, "seq": ev.seq, "cursor": ev.seq,
                                    "kind": ev.kind, "conversationId": conv_id, "conversation_id": conv_id,
                                    "created_at_ms": ev.created_at_ms, "payload": ev.payload
                                })) { return; }
                            }
                        }
                        Err(_) => break,
                    }
                }

                // Durable background changes can arrive without a parent event.
                if resync || (emit_task_projection && had_activity)
                    || last_durable_poll.elapsed() >= Duration::from_secs(2)
                {
                    let Ok(fresh) = crate::runtime_state::conversation_task_list(&store, &conv_id, locale) else { break; };
                    last_durable_poll = Instant::now();
                    if resync || emit_task_projection { cursor = cursor.max(fresh.cursor); }
                    if resync || fresh.tasks != last.tasks || fresh.todos != last.todos {
                        had_activity = true;
                        revision = revision.saturating_add(1).max(cursor);
                        if !send(task_list_frame(&wire_id, cursor, revision, &fresh.tasks, &fresh.todos)) {
                            return;
                        }
                    }
                    last = fresh;
                }
                if oneshot || deadline.is_some_and(|d| Instant::now() >= d) {
                    let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                    break;
                }
                idle_poll_ms = if had_activity { 50 } else { (idle_poll_ms * 2).min(500) };
                let interval = Duration::from_millis(idle_poll_ms);
                let delay = deadline.map_or(interval, |d| interval.min(d.saturating_duration_since(Instant::now())));
                if !delay.is_zero() { std::thread::sleep(delay); }
            }
        });
    if producer.is_err() {
        let _ = req.respond(Response::from_string(r#"{"error":"service_unavailable"}"#).with_status_code(StatusCode(503)));
        return;
    }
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
