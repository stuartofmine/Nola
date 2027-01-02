// SPDX-License-Identifier: AGPL-3.0-only
//! Durable receipt of a remote turn. An incomplete journal cannot release the
//! foreground run. Duplicate pages and commits never append a second message.
use super::{canonical_json_value, projection, run_journal};
use crate::json_args::JsonValueExt;
use nola_store::{db::ConversationSourceOwner, Store, StoreError, StoreTx};
use nola_types::sha256_hex;
use serde_json::{json, Value};
use std::collections::HashSet;

type Result<T> = std::result::Result<T, StoreError>;
type Response = std::result::Result<Value, (&'static str, String)>;

fn mismatch() -> StoreError {
    StoreError::Conflict("journal owner, cursor or page mismatch".into())
}

fn counter(value: &Value) -> Result<usize> {
    if let Some(n) = value.as_u64() {
        return usize::try_from(n).map_err(|_| mismatch());
    }
    let text = value.as_str().ok_or_else(mismatch)?;
    text.parse::<usize>()
        .ok()
        .filter(|n| n.to_string() == text)
        .ok_or_else(mismatch)
}

fn required(value: &Value) -> Result<&str> {
    value.as_str().filter(|s| !s.trim().is_empty()).ok_or_else(mismatch)
}

struct Reception<'a> {
    host: &'a str,
    conv: &'a str,
    run: &'a str,
    assistant: &'a str,
    seal: &'a Value,
    total: usize,
    heads: usize,
    key: String,
    manifest: String,
}

impl<'a> Reception<'a> {
    fn checked(tx: &StoreTx<'_>, args: &'a Value, seal: &'a Value) -> Result<Self> {
        let host = args
            .str_non_empty(&["source_host_id", "sourceHostID"])
            .ok_or_else(mismatch)?;
        let identity = &seal["identity"];
        let conv = required(&identity["conversation_id"])?;
        let run = required(&identity["run_id"])?;
        let assistant = required(&identity["assistant_message_id"])?;
        let epoch = required(&identity["source_store_epoch"])?;
        let total = counter(&seal["entry_count"])?;
        let heads = counter(&seal["heads_count"])?;
        let children = counter(&seal["child_receipt_count"])?;
        let transition = required(&seal["transition_id"])?;
        let manifest_digest = required(&seal["manifest_digest"])?;
        let result = &seal["result"];
        let digest = sha256_hex(canonical_json_value(result).to_string().as_bytes());
        let expected = run_journal::terminal_digest(conv, run, &digest, manifest_digest, transition);
        if seal["protocol_version"] != 1
            || heads == 0
            || heads.checked_add(children) != Some(total)
            || seal["admission"]["identity"] != *identity
            || seal["completed_at_ms"].as_i64().is_none()
            || result["conversation_id"] != conv
            || result["run_id"] != run
            || seal["result_digest"] != digest
            || seal["seal_digest"] != expected
            || tx.snapshot().conversation_source_owner(conv)? != ConversationSourceOwner::remote(host, epoch)
            || tx.get_kv(&format!("received_admission:{host}:{conv}:{run}"))?.as_ref() != Some(&seal["admission"])
        {
            return Err(mismatch());
        }
        Ok(Self {
            host,
            conv,
            run,
            assistant,
            seal,
            total,
            heads,
            key: format!("terminal_reception:{host}:{conv}:{run}"),
            manifest: format!("terminal_manifest_staged:{host}:{conv}:{run}"),
        })
    }

    fn state(&self, next: usize, committed: bool) -> Value {
        json!({"seal":self.seal, "next_entry":next.to_string(), "manifest_complete":next==self.total, "committed":committed})
    }

    fn previous(&self, tx: &StoreTx<'_>) -> Result<Option<Value>> {
        let state = tx.get_kv(&self.key)?;
        if let Some(previous) = &state {
            let progress = counter(&previous["next_entry"])?;
            if previous["seal"] != *self.seal
                || progress > self.total
                || previous["manifest_complete"].as_bool() != Some(progress == self.total)
                || (previous["committed"] == true && progress != self.total)
            {
                return Err(mismatch());
            }
        }
        Ok(state)
    }

    fn begin(&self, tx: &StoreTx<'_>) -> Result<Value> {
        if let Some(current) = self.previous(tx)? {
            return Ok(current);
        }
        let initial = self.state(0, false);
        tx.set_kv(&self.key, &initial)?;
        Ok(initial)
    }

    fn stage(&self, tx: &StoreTx<'_>, page: &Value) -> Result<Value> {
        let current = self.previous(tx)?.ok_or_else(mismatch)?;
        let cursor = counter(&current["next_entry"])?;
        let start = counter(&page["after_entry"])?;
        let next = counter(&page["next_entry"])?;
        let items = page["entries"].as_array().ok_or_else(mismatch)?;
        if start > cursor
            || next > self.total
            || next.checked_sub(start) != Some(items.len())
            || page["complete"].as_bool() != Some(next == self.total)
            || (next < self.total && items.is_empty())
            || items.len() > 64
        {
            return Err(mismatch());
        }
        let mut staged = match tx.get_kv(&self.manifest)? {
            None => Vec::new(),
            Some(Value::Array(entries)) => entries,
            _ => return Err(mismatch()),
        };
        if staged.len() != cursor {
            return Err(mismatch());
        }
        if next <= cursor {
            return if staged.get(start..next) == Some(items.as_slice()) {
                Ok(current)
            } else {
                Err(mismatch())
            };
        }
        if start != cursor || current["committed"] != false {
            return Err(mismatch());
        }
        staged.extend(items.iter().cloned());
        self.validate_entries(&staged, None)?;
        let state = self.state(next, false);
        tx.set_kv(&self.manifest, &Value::Array(staged))?;
        tx.set_kv(&self.key, &state)?;
        Ok(state)
    }

    fn validate_entries(&self, entries: &[Value], committed: Option<&StoreTx<'_>>) -> Result<()> {
        let mut messages = HashSet::new();
        let mut receipts = HashSet::new();
        for entry in entries {
            match entry["kind"].as_str() {
                Some("assistant") => {
                    let through = &entry["through"];
                    let identity = &through["identity"];
                    let message = required(&identity["assistant_message_id"])?;
                    if !messages.insert(message)
                        || identity["conversation_id"] != self.conv
                        || identity["run_id"] != self.run
                        || identity["source_store_epoch"] != self.seal["identity"]["source_store_epoch"]
                        || counter(&through["sequence"])? == 0
                        || required(&through["record_digest"])?.len() != 64
                    {
                        return Err(mismatch());
                    }
                    if let Some(tx) = committed {
                        let cursor = run_journal::reception_cursor(|key| tx.get_kv(key), self.host, identity)?;
                        if cursor != *through {
                            return Err(mismatch());
                        }
                    }
                }
                Some("child_receipt") => {
                    if !receipts.insert(required(&entry["receipt_id"])?) || entry["parent_turn_id"] != self.run {
                        return Err(mismatch());
                    }
                }
                _ => return Err(mismatch()),
            }
        }
        if messages.len() > self.heads || receipts.len() > self.total - self.heads || entries.len() > self.total {
            return Err(mismatch());
        }
        if entries.len() == self.total {
            if !messages.contains(self.assistant) || messages.len() != self.heads {
                return Err(mismatch());
            }
            // The v2 publisher emits exactly one assistant manifest entry.
            if let [entry] = entries {
                if self.seal["manifest_digest"] != run_journal::manifest_entry_digest(entry) {
                    return Err(mismatch());
                }
            }
        }
        Ok(())
    }

    fn public_text(&self, tx: &StoreTx<'_>) -> Result<String> {
        let prefix = format!("{}:{}:", self.conv, self.run);
        let mut parts = tx.list_module_records_with_prefix::<Value>("assistant_journal_part", &prefix)?;
        parts.retain(|part| {
            part["identity"] == self.seal["identity"]
                && part["metadata"]["kind"] == "text"
                && part["metadata"]["data"]["visibility"] == "public"
        });
        parts.sort_by_key(|part| counter(&part["order_key"]["position"]).unwrap_or(0));
        let mut body = String::new();
        for part in parts {
            let Some(markdown) = part["bodies"]
                .as_array()
                .and_then(|items| items.iter().find(|entry| entry["field"] == "markdown"))
            else {
                continue;
            };
            let pid = required(&part["part_id"])?;
            let record = tx
                .get_kv(&format!("assistant_journal_content:{prefix}{pid}:markdown"))?
                .ok_or_else(mismatch)?;
            let text = record["text"].as_str().ok_or_else(mismatch)?;
            if record["sha256"] != markdown["content_root"] || counter(&markdown["utf8_bytes"])? != text.len() {
                return Err(mismatch());
            }
            if text.is_empty() {
                continue;
            }
            if !body.is_empty() {
                body.push_str("\n\n");
            }
            body.push_str(text);
        }
        Ok(body)
    }

    fn commit(&self, tx: &StoreTx<'_>) -> Result<(Value, bool)> {
        let previous = self.previous(tx)?.ok_or_else(mismatch)?;
        if previous["committed"] == true {
            return Ok((previous, false));
        }
        if previous["manifest_complete"] != true {
            return Err(mismatch());
        }
        let entries = tx.get_kv(&self.manifest)?.ok_or_else(mismatch)?;
        let entries = entries
            .as_array()
            .filter(|items| items.len() == self.total)
            .ok_or_else(mismatch)?;
        self.validate_entries(entries, Some(tx))?;
        let (conv, run) = (self.conv, self.run);
        let seal_key = format!("run_terminal_seal:{conv}:{run}");
        if tx.get_kv(&seal_key)?.is_some_and(|saved| saved != *self.seal) {
            return Err(mismatch());
        }
        let status = match self.seal["result"]["value"]["kind"].as_str() {
            Some("answered" | "action_completed" | "delegation_accepted") => "completed",
            Some("failed") => "failed",
            Some("cancelled") => "cancelled",
            Some("incomplete" | "blocked") => "incomplete",
            _ => return Err(mismatch()),
        };
        if !tx.has_assistant_reply(conv, run, self.assistant)? {
            let completed = &self.seal["completed_at_ms"];
            let created = entries
                .iter()
                .find(|entry| entry["through"]["identity"] == self.seal["identity"])
                .and_then(|entry| entry["created_at_ms"].as_i64())
                .or_else(|| completed.as_i64())
                .ok_or_else(mismatch)?;
            tx.append_event(conv,"assistant_message",json!({
                "id":self.assistant, "message_id":self.assistant, "run_id":run, "role":"assistant",
                "status":status, "content": self.public_text(tx)?, "created_at_ms":created, "completed_at_ms":completed
            }),50_000)?;
        }
        tx.set_kv(&seal_key, self.seal)?;
        tx.set_kv(&format!("run_terminal_manifest:{conv}:{run}"), &json!(entries))?;
        // Only a turn that this device followed is news. An old one that arrives with a chat is not.
        if let Some(followed) = tx.get_kv(&format!("current_run:{conv}"))?.filter(|owner| owner["run_id"] == run) {
            let since = followed["updated_at_ms"].as_i64().unwrap_or(i64::MAX);
            let took = self.seal["completed_at_ms"].as_i64().unwrap_or(0).saturating_sub(since).max(0) as u64;
            crate::notices::turn_received(tx, conv, run, status, std::time::Duration::from_millis(took))?;
        }
        run_journal::clear_matching_run_tx(tx, conv, run)?;
        let state = self.state(self.total, true);
        tx.set_kv(&self.key, &state)?;

        let meta_key = crate::web_api::session_meta_key(conv);
        let mut meta = tx
            .get_kv(&meta_key)?
            .unwrap_or_else(|| json!({"isPinned":false, "configurationRevision":1}));
        let revision = meta["revision"]
            .as_u64()
            .unwrap_or(1)
            .checked_add(1)
            .ok_or_else(mismatch)?;
        meta.as_object_mut()
            .ok_or_else(mismatch)?
            .insert("revision".into(), json!(revision));
        tx.set_kv(&meta_key, &meta)?;
        tx.append_event(
            &Store::conversation_projection_scope(conv),
            "projection",
            projection::projection_event(conv, json!({"type":"invalidate_projection","revision":revision})),
            50_000,
        )?;
        Ok((state, true))
    }
}

fn command(store: &Store, op: impl FnOnce(&StoreTx<'_>) -> Result<(Value, bool)>) -> Response {
    let (state, wake) = store.with_write_tx(op).map_err(|e| match e {
        StoreError::Conflict(_) => ("invalid_argument", e.to_string()),
        _ => ("storage_error", e.to_string()),
    })?;
    if wake {
        projection::notify_projection_waiters();
    }
    Ok(state)
}

pub(super) fn dispatch_begin_receive_assistant_run_terminal(store: &Store, args: &Value) -> Response {
    command(store, |tx| {
        Ok((Reception::checked(tx, args, &args["seal"])?.begin(tx)?, false))
    })
}

pub(super) fn dispatch_stage_assistant_run_terminal_manifest(store: &Store, args: &Value) -> Response {
    let page = &args["page"];
    command(store, |tx| {
        Ok((Reception::checked(tx, args, &page["seal"])?.stage(tx, page)?, false))
    })
}

pub(super) fn dispatch_commit_received_assistant_run_terminal(store: &Store, args: &Value) -> Response {
    command(store, |tx| Reception::checked(tx, args, &args["seal"])?.commit(tx))
}
