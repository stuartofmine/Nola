// SPDX-License-Identifier: AGPL-3.0-only
//! Queue storage is scoped to the conversation database, not a process.
//! A phone may enqueue through the HTTP Host and return to an embedded client.
use super::message_queue::MessageQueue;
use nola_engine::{
    runtime::{HostSend, QueuedMessageItem},
    ConversationRuntime,
};
use nola_store::{Store, StoreError, StoreTx};
use crate::json_args::JsonValueExt;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

type Result<T> = std::result::Result<T, &'static str>;
type Change = (QueuedMessageItem, Vec<QueuedMessageItem>, bool);

const PREFIX: &str = "session_queue:";

fn key(id: &str) -> String {
    format!("{PREFIX}{id}")
}

pub(crate) fn conversations(store: &Store) -> Vec<String> {
    let rows = store.list_kv_prefix(PREFIX).unwrap_or_default();
    rows.into_iter().map(|(key, _)| key[PREFIX.len()..].to_owned()).collect()
}

fn decode(value: Option<Value>) -> std::result::Result<MessageQueue, StoreError> {
    match value {
        None => Ok(MessageQueue::default()),
        Some(raw) => Ok(serde_json::from_value(raw)?),
    }
}

pub(super) fn in_snapshot(
    view: &nola_store::db::StoreSnapshot<'_>,
    id: &str,
) -> std::result::Result<Vec<QueuedMessageItem>, StoreError> {
    decode(view.get_kv(&key(id))?).map(MessageQueue::into_messages)
}

pub(crate) fn list(store: &Store, id: &str) -> Result<Vec<QueuedMessageItem>> {
    store
        .get_kv(&key(id))
        .and_then(decode)
        .map(MessageQueue::into_messages)
        .map_err(|_| "storage_error")
}

/// How the last reply ended, whichever client or process ran it. `None` while
/// the last question has no reply, and before the first one.
pub(crate) fn last_reply_status(
    store: &Store,
    id: &str,
) -> std::result::Result<Option<String>, StoreError> {
    let last = store.last_event(id, &[
        "chat_user", "user_message", "chat_assistant", "assistant_message",
        "turn_completed", "turn_failed", "run_error",
    ])?;
    Ok(last.and_then(|event| {
        let stored = event.payload["status"].as_str();
        Some(match event.kind.as_str() {
            "chat_user" | "user_message" => return None,
            "turn_failed" | "run_error" => stored.unwrap_or("failed"),
            // A terminal keeps only what the engine itself wrote.
            "turn_completed" => stored.unwrap_or_else(|| {
                nola_engine::runtime::turn_completion_status(
                    event.payload["cancelled"] == true,
                    event.payload["stop_reason"].as_str(),
                    event.payload["final_text"].as_str().unwrap_or_default(),
                    false,
                )
            }),
            // Older replies were only stored when they were complete.
            _ => stored.unwrap_or("completed"),
        }
        .to_owned())
    }))
}

#[derive(Clone, Copy)]
pub(crate) struct Queue<'a> {
    store: &'a Store,
    runtime: &'a std::sync::Arc<ConversationRuntime>,
    id: &'a str,
}

impl<'a> Queue<'a> {
    pub(crate) fn new(
        store: &'a Store,
        runtime: &'a std::sync::Arc<ConversationRuntime>,
        id: &'a str,
    ) -> Self {
        Self { store, runtime, id }
    }

    /// Use the same IMMEDIATE transaction for the handoff check, FIFO head,
    /// admission and event. An unknown record cannot be silently rewritten.
    fn change<T>(
        self,
        check_owner: bool,
        apply: impl FnOnce(&mut MessageQueue, &StoreTx<'_>) -> Result<T>,
    ) -> Result<(T, Vec<QueuedMessageItem>)> {
        let id = self.id;
        let key = key(id);
        let mut rejection = None;
        let result = self
            .store
            .with_write_tx(|tx| {
                if tx.conversation_deleted(id)? {
                    rejection = Some("conversation_not_found");
                    return Err(StoreError::Other("conversation_not_found".into()));
                }
                if check_owner {
                    crate::continuity::authorize_tx(tx, id)?;
                }
                let mut queue = decode(tx.get_kv(&key)?)?;
                let value = match apply(&mut queue, tx) {
                    Ok(value) => value,
                    Err(code) => {
                        rejection = Some(code);
                        return Err(StoreError::Other(code.into()));
                    }
                };
                if queue.is_empty() {
                    tx.delete_kv(&key)?;
                } else {
                    tx.set_kv(&key, &serde_json::to_value(&queue)?)?;
                }
                Ok((value, queue.into_messages()))
            })
            .map_err(|error| {
                rejection.unwrap_or_else(|| crate::continuity::map_storage(error).0)
            })?;
        self.runtime.note_queue_change(id);
        Ok(result)
    }

    fn update(
        self,
        steer: bool,
        expected: Option<&str>,
        edit: impl FnOnce(&mut MessageQueue) -> Result<QueuedMessageItem>,
    ) -> Result<Change> {
        let ((item, run), list) = self.change(true, |queue, _| {
            let run = if steer {
                self.runtime.queue_target(self.id, expected)?
            } else {
                None
            };
            Ok((edit(queue)?, run))
        })?;
        // Neither SQLite nor the runtime lock is held while waking an approval.
        let cancelled = run.is_some_and(|run| self.runtime.request_cancel_run(self.id, &run));
        Ok((item, list, cancelled))
    }

    /// With `host`, the host sends the message when its turn comes. Otherwise
    /// the calling client does.
    pub(crate) fn enqueue(
        self,
        content: &str,
        mode: &str,
        expected: Option<&str>,
        host: Option<HostSend>,
    ) -> Result<Change> {
        let steer = mode.eq_ignore_ascii_case("steer");
        self.update(steer, expected, |q| {
            let item = q.enqueue(content, steer)?;
            Ok(host.and_then(|host| q.hand_to_host(&item.id, host)).unwrap_or(item))
        })
    }

    pub(crate) fn steer(
        self,
        item: &str,
        expected: Option<&str>,
        host: Option<HostSend>,
    ) -> Result<Change> {
        let missing = if expected.is_some() {
            "queued_message_stale"
        } else {
            "not_found"
        };
        self.update(true, expected, |q| {
            let item = q.steer(item, missing)?;
            Ok(host.and_then(|host| q.hand_to_host(&item.id, host)).unwrap_or(item))
        })
    }

    /// Stop what the host would send by itself. The messages stay.
    pub(crate) fn hold(self, keep_steered: bool, error: Option<nola_types::CanonicalError>) -> Result<()> {
        if !list(self.store, self.id)?.iter().any(|item| item.host_send.is_some()) {
            return Ok(());
        }
        self.change(false, |q, _| {
            q.hold(keep_steered, error);
            Ok(())
        })
        .map(|_| ())
    }

    pub(crate) fn remove(self, item: &str) -> Result<(bool, Vec<QueuedMessageItem>)> {
        self.change(true, |q, _| Ok(q.remove(item)))
    }

    pub(crate) fn pop(self) -> Result<(Option<QueuedMessageItem>, Vec<QueuedMessageItem>)> {
        self.change(true, |q, _| Ok(q.pop()))
    }

    pub(crate) fn runner(
        self,
        item: &str,
        submission: &str,
        action: &str,
        content: &str,
    ) -> Result<Vec<QueuedMessageItem>> {
        self.change(true, |q, _| {
            if action == "reserve" {
                self.runtime.queue_target(self.id, Some(""))?;
            }
            q.runner_admission(item, submission, action, content)
        })
        .map(|(_, items)| items)
    }

    pub(crate) fn reserve(
        self,
        item: &str,
        content: &str,
        cancel: &std::sync::Arc<AtomicBool>,
    ) -> Result<Reservation> {
        let submission = nola_types::new_id();
        self.change(true, |q, _| {
            if cancel.load(Ordering::Acquire)
                || !self
                    .runtime
                    .cancel_flag_for(self.id)
                    .is_some_and(|flag| std::sync::Arc::ptr_eq(&flag, cancel))
            {
                return Err("queued_message_stale");
            }
            q.runner_admission(item, &submission, "reserve", content)
        })?;
        Ok(Reservation {
            store: self.store.clone(),
            runtime: self.runtime.clone(),
            id: self.id.to_owned(),
            item: item.to_owned(),
            submission,
            settled: false,
        })
    }
}

pub(crate) struct Reservation {
    store: Store,
    runtime: std::sync::Arc<ConversationRuntime>,
    id: String,
    item: String,
    submission: String,
    settled: bool,
}

impl Reservation {
    fn queue(&self) -> Queue<'_> {
        Queue::new(&self.store, &self.runtime, &self.id)
    }

    /// Consume only if the matching user event was durably recorded.
    pub(crate) fn append(mut self, payload: Value, limit: i64) -> Result<()> {
        self.queue().change(true, |q, tx| {
            q.runner_admission(&self.item, &self.submission, "commit", "")?;
            tx.append_event(&self.id, "chat_user", payload, limit)
                .map_err(|_| "storage_error")?;
            Ok(())
        })?;
        self.settled = true;
        Ok(())
    }

    /// Commit this reserved queue item inside an existing write transaction.
    /// Caller MUST call `finish_tx_commit()` after the transaction commits.
    pub(crate) fn commit_in_tx(&self, tx: &StoreTx<'_>) -> std::result::Result<(), StoreError> {
        let k = key(&self.id);
        let mut queue = decode(tx.get_kv(&k)?)?;
        queue
            .runner_admission(&self.item, &self.submission, "commit", "")
            .map_err(|code| StoreError::Other(code.into()))?;
        if queue.is_empty() {
            tx.delete_kv(&k)?;
        } else {
            tx.set_kv(&k, &serde_json::to_value(&queue)?)?;
        }
        Ok(())
    }

    /// Mark an in-tx commit as settled and notify runtime observers of the queue change.
    pub(crate) fn finish_tx_commit(mut self) {
        self.settled = true;
        self.runtime.note_queue_change(&self.id);
    }

    /// Commit a reserved queue item directly when no user message event is written.
    pub(crate) fn commit(mut self) -> Result<()> {
        self.queue().change(true, |q, _| {
            q.runner_admission(&self.item, &self.submission, "commit", "")
        })?;
        self.settled = true;
        Ok(())
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if !self.settled {
            // If control changed during setup we can still release our own
            // reservation. This cannot pop, move or overwrite another item.
            let _ = self.queue().change(false, |q, _| {
                q.runner_admission(&self.item, &self.submission, "release", "")
            });
        }
    }
}

/// The queue commands of every transport. `host` is the client on whose behalf
/// the host sends a new or moved message. Without it that client sends it.
pub(crate) fn command(
    store: &Store,
    kind: &str,
    args: &Value,
    host: Option<HostSend>,
) -> std::result::Result<Value, crate::continuity::Error> {
    let code = |code: &'static str| (code, code.to_owned());
    let required = |keys: &[&str], missing: &str| {
        args.req_str_non_empty(keys, "invalid_params", missing)
    };
    let target = || match args.get("expected_run_id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(run)) => Ok(Some(run.as_str())),
        _ => Err(("invalid_params", "invalid expected_run_id".to_owned())),
    };
    let item_id = || required(&["item_id", "itemId", "id"], "missing item_id");
    let runtime = crate::shared_conversation_runtime();
    let id = crate::daemon::req_conv_param(args)?;
    let id = super::resolve_canonical_session_id(store, id);
    let queue = Queue::new(store, &runtime, &id);
    let changed = |(item, list, cancelled): Change| {
        json!({"ok": true, "item": item, "queued_messages": list, "cancelled_active": cancelled})
    };
    match kind {
        "conversation_queue_enqueue" => {
            let content = required(&["content", "text", "message"], "missing content")?;
            queue
                .enqueue(content, args.str_or(&["mode"], "queue"), target()?, host)
                .map(changed)
                .map_err(code)
        }
        "conversation_queue_steer_now" => {
            let item = item_id()?;
            queue.steer(item, target()?, host).map(changed).map_err(|error| match error {
                "not_found" => (error, format!("queued message '{item}' not found")),
                _ => code(error),
            })
        }
        "conversation_queue_remove" => {
            let (removed, list) = queue.remove(item_id()?).map_err(code)?;
            Ok(json!({"ok": true, "removed": removed, "queued_messages": list}))
        }
        "conversation_queue_pop" => {
            let (item, list) = queue.pop().map_err(code)?;
            Ok(json!({"ok": true, "item": item, "queued_messages": list}))
        }
        "conversation_queue_admission" => {
            let item = required(&["queued_message_id"], "missing queued_message_id")?;
            let submission = required(&["submission_id"], "missing submission_id")?;
            let action = required(&["action"], "missing action")?;
            if submission.len() > 128 {
                return Err(("invalid_params", "invalid submission_id".to_owned()));
            }
            let list = queue
                .runner(item, submission, action, args.str_or(&["content"], ""))
                .map_err(code)?;
            Ok(json!({"ok": true, "removed": action == "commit", "queued_messages": list}))
        }
        _ => Err(code("invalid_params")),
    }
}
