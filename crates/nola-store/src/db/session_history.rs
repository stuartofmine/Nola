// SPDX-License-Identifier: Apache-2.0
//! Transactional session branching, rewinding and idempotent resend preparation.

use super::{Store, StoreError};
use nola_types::{now_ms, Session};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::Value;

/// A client can address a turn by event sequence or by its opaque message ID.
#[derive(Clone, Copy)]
pub enum HistoryBoundary<'a> {
    Sequence(i64),
    Message(&'a str),
}

impl HistoryBoundary<'_> {
    fn resolve(self, tx: &Transaction<'_>, scope: &str) -> Result<i64, StoreError> {
        match self {
            Self::Sequence(seq) => Ok(seq),
            Self::Message(id) => Ok(tx.query_row(
                "SELECT seq FROM events WHERE scope=?1
                 AND kind IN ('user_message','chat_user','assistant_message','chat_assistant','turn_completed')
                 AND LOWER(COALESCE(NULLIF(COALESCE(json_extract(payload_json,'$.id'),
                     json_extract(payload_json,'$.message_id')),''),'msg-' || seq))=LOWER(?2)
                 ORDER BY seq LIMIT 1",
                params![scope, id], |row| row.get(0),
            )?),
        }
    }

    /// A recovered user input has no raw sequence. For a destructive rewind
    /// its paired assistant marks the start of the same turn.
    fn resolve_for_rewind(self, tx: &Transaction<'_>, scope: &str) -> Result<i64, StoreError> {
        match (self, self.resolve(tx, scope)) {
            (Self::Message(id), Err(e)) if e.is_missing_row() => recovered_paired_inputs(tx, scope)?
                .into_iter().find(|(_, input)| input["id"].as_str() == Some(id))
                .map(|(seq, _)| seq).ok_or(e),
            (_, result) => result,
        }
    }
}

/// Recover displayable input only from a surviving, admitted paired reply. The original
/// event log, its opaque sequence numbers, FTS index and remote-request ledger stay intact.
fn recovered_paired_inputs(conn: &Connection, scope: &str) -> Result<Vec<(i64, Value)>, StoreError> {
    let mut stmt = conn.prepare_cached(
        "SELECT e.seq, e.payload_json, q.value_json, r.value_json, q.updated_at_ms
         FROM events e
         JOIN kv q ON q.key='remote_sub_req:' || e.scope || ':' || json_extract(e.payload_json,'$.run_id')
         JOIN kv r ON r.key='remote_sub_receipt:' || e.scope || ':' || json_extract(e.payload_json,'$.run_id')
         JOIN kv d ON d.key='remote_sub_req_digest:' || e.scope || ':' || json_extract(r.value_json,'$.request_digest')
                    AND d.value_json=q.value_json
         WHERE e.scope=?1 AND e.kind='assistant_message'
           AND NOT (e.seq=(SELECT min(seq) FROM events WHERE scope=e.scope)
                    AND (SELECT min_retained_seq FROM event_watermarks WHERE scope=e.scope)>1 AND e.seq>1)
           AND NOT EXISTS(SELECT 1 FROM kv WHERE key='conversation_tombstone:' || e.scope)
           AND NOT EXISTS(SELECT 1 FROM kv WHERE key='msg_admission:' || e.scope || ':' || json_extract(q.value_json,'$.user_message_id'))
           AND NOT EXISTS(SELECT 1 FROM kv archived WHERE
               archived.key >= 'msg_admission:' || e.scope || ':superseded:'
               AND archived.key < 'msg_admission:' || e.scope || ':superseded;'
               AND json_extract(archived.value_json,'$.conversation_id')=e.scope
               AND (json_extract(archived.value_json,'$.payload.run_id')=json_extract(e.payload_json,'$.run_id')
                    OR json_extract(archived.value_json,'$.payload.id')=json_extract(q.value_json,'$.user_message_id')))
         ORDER BY e.seq")?;
    let mut rows = stmt.query([scope])?;
    let mut candidates = Vec::new();
    while let Some(row) = rows.next()? {
        let reply: Value = serde_json::from_str(&row.get::<_, String>(1)?)?;
        let request: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let receipt: Value = serde_json::from_str(&row.get::<_, String>(3)?)?;
        let identity = &receipt["identity"];
        let admitted = &receipt["admission"]["identity"];
        let Some(user) = request["user_message_id"].as_str().filter(|s| !s.is_empty()) else { continue };
        let Some(assistant) = request["assistant_message_id"].as_str().filter(|s| !s.is_empty()) else { continue };
        let Some(run) = request["submission_id"].as_str().filter(|s| !s.is_empty()) else { continue };
        let Some(content) = request["content"].as_str().filter(|s| !s.is_empty()) else { continue };
        let Some(last) = request["messages"].as_array().and_then(|m| m.last()) else { continue };
        if user == assistant || reply["id"] != assistant || reply["message_id"] != assistant
            || reply["role"] != "assistant" || reply["run_id"] != run || request["conversationId"] != scope
            || receipt["phase"] != "admitted" || identity["conversation_id"] != scope
            || identity["assistant_message_id"] != assistant || identity["user_message_id"] != user
            || identity["submission_id"] != run || admitted["conversation_id"] != scope
            || admitted["assistant_message_id"] != assistant || admitted["run_id"] != run
            || request["client_id"].as_str().is_none_or(str::is_empty) || identity["client_id"] != request["client_id"]
            || request["expected_host_id"].as_str().is_none_or(str::is_empty) || identity["source_host_id"] != request["expected_host_id"]
            || last["role"] != "user" || last["content"] != content {
            continue;
        }
        let seq = row.get(0)?;
        candidates.push((seq, serde_json::json!({
            "id": user, "run_id": run, "role": "user", "content": content,
            "attachments": [], "reasoning": "", "toolCalls": [], "createdAtMs": row.get::<_, i64>(4)?
        })));
    }
    if candidates.is_empty() { return Ok(candidates); }
    // Refuse ambiguous IDs, already represented turns, pruned beginnings and
    // conflicting user-before-assistant histories without a stable user identity.
    let mut ids = std::collections::HashSet::new();
    let mut runs = std::collections::HashSet::new();
    let mut conflicts = std::collections::HashSet::new();
    let mut assistant_runs = std::collections::HashMap::new();
    let mut last_user = false;
    let mut visible = conn.prepare_cached(
        "SELECT seq, kind, payload_json FROM events WHERE scope=?1 AND kind IN
         ('user_message','chat_user','assistant_message','chat_assistant','turn_completed') ORDER BY seq")?;
    let mut visible_rows = visible.query([scope])?;
    while let Some(row) = visible_rows.next()? {
        let payload: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let kind = row.get::<_, String>(1)?;
        let is_user = matches!(kind.as_str(), "user_message" | "chat_user");
        if let Some(id) = payload["id"].as_str().or(payload["message_id"].as_str()) { ids.insert(id.to_owned()); }
        if is_user {
            if let Some(run) = payload["run_id"].as_str() { runs.insert(run.to_owned()); }
        } else {
            if kind == "assistant_message" {
                if let Some(run) = payload["run_id"].as_str() {
                    *assistant_runs.entry(run.to_owned()).or_insert(0) += 1;
                }
            }
            if last_user { conflicts.insert(row.get::<_, i64>(0)?); }
        }
        last_user = is_user;
    }
    let mut duplicate_ids = std::collections::HashSet::new();
    let mut first_ids = std::collections::HashSet::new();
    for (_, item) in &candidates {
        if !first_ids.insert(item["id"].clone()) { duplicate_ids.insert(item["id"].clone()); }
    }
    candidates.retain(|(seq, m)| !conflicts.contains(seq) && !duplicate_ids.contains(&m["id"])
        && !ids.contains(m["id"].as_str().unwrap_or_default())
        && !runs.contains(m["run_id"].as_str().unwrap_or_default())
        && assistant_runs.get(m["run_id"].as_str().unwrap_or_default()) == Some(&1));
    Ok(candidates)
}

impl Store {
    pub fn recovered_paired_inputs(&self, scope: &str) -> Result<Vec<(i64, Value)>, StoreError> {
        self.with_conn(|conn| recovered_paired_inputs(conn, scope))
    }

    /// Event scope for the canonical projection of a conversation.
    pub fn conversation_projection_scope(conversation_id: &str) -> String {
        format!("__proj__:{conversation_id}")
    }

    /// Copy a transcript and its model state from the same database snapshot.
    pub fn branch_session(
        &self,
        source: &str,
        dest: &Session,
        through: Option<HistoryBoundary<'_>>,
    ) -> Result<(), StoreError> {
        self.run_write_tx(|tx| {
            tx.execute(
                "INSERT INTO sessions (id,title,workspace_root,model_connection,model_id,created_at_ms,updated_at_ms)
                 VALUES (?1,?2,?3,?4,?5,?6,?7)",
                params![dest.id, dest.title, dest.workspace_root, dest.model_connection, dest.model_id,
                        dest.created_at_ms, dest.updated_at_ms],
            )?;
            let last = through.map(|boundary| boundary.resolve(tx, source)).transpose()?.unwrap_or(i64::MAX);
            tx.execute("INSERT INTO events SELECT ?2,seq,kind,payload_json,created_at_ms FROM events
                        WHERE scope=?1 AND seq<=?3", params![source, dest.id, last])?;
            tx.execute("INSERT INTO events_fts(scope_id,seq,kind,text)
                        SELECT ?2,seq,kind,text FROM events_fts WHERE scope_id=?1 AND CAST(seq AS INTEGER)<=?3",
                        params![source, dest.id, last])?;
            tx.execute("INSERT INTO event_watermarks SELECT ?1,MIN(seq),MAX(seq) FROM events
                        WHERE scope=?1 HAVING COUNT(*)>0", [&dest.id])?;
            for prefix in ["session_state", "conv_meta", "conv_knowledge"] {
                tx.execute("INSERT INTO kv(key,value_json,updated_at_ms)
                            SELECT ?2,value_json,updated_at_ms FROM kv WHERE key=?1",
                           params![format!("{prefix}:{source}"), format!("{prefix}:{}", dest.id)])?;
            }
            if let Some(from) = last.checked_add(1) {
                trim_model_history(tx, source, &dest.id, from)?;
            }
            Ok(())
        })
    }

    /// Delete events at or after `from_seq` within `scope` (for Edit & Resend / Regenerate).
    pub fn truncate_events_from(&self, scope: &str, from_seq: i64) -> Result<usize, StoreError> {
        self.truncate_at(scope, HistoryBoundary::Sequence(from_seq), false)
            .map(|(_, count)| count)
    }

    pub fn truncate_at(
        &self,
        scope: &str,
        boundary: HistoryBoundary<'_>,
        keep: bool,
    ) -> Result<(i64, usize), StoreError> {
        self.run_write_tx(|tx| {
            let seq = if keep { boundary.resolve(tx, scope)? } else { boundary.resolve_for_rewind(tx, scope)? };
            let from = if keep { seq.saturating_add(1) } else { seq };
            Ok((from, truncate(tx, scope, from)?))
        })
    }

    /// Capture both the requested edit point and the latest user sequence for a stale-edit check.
    pub fn user_turn_for_edit(&self, scope: &str, seq: Option<i64>) -> Result<Option<(i64, i64, String)>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn.query_row(
                "WITH users AS (SELECT seq, payload_json FROM events WHERE scope=?1 AND kind IN ('chat_user','user_message'))
                 SELECT seq,(SELECT MAX(seq) FROM users),COALESCE(json_extract(payload_json,'$.content'),json_extract(payload_json,'$.text'),'')
                 FROM users WHERE ?2 IS NULL OR seq=?2 ORDER BY seq DESC LIMIT 1",
                params![scope,seq], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional()?)
        })
    }

    /// Rewind and commit the edited user input in one transaction. Monotonic user
    /// sequences reject stale windows and repeated submissions of the same edit.
    pub fn replace_user_turn(&self, scope: &str, from: i64, latest_user: i64, payload: Value)
        -> Result<bool, StoreError>
    {
        self.with_write_tx(|store| {
            let tx = store.tx;
            let (found, latest): (bool, Option<i64>) = tx.query_row(
                "SELECT count(CASE WHEN seq=?2 THEN 1 END)>0, max(seq) FROM events
                 WHERE scope=?1 AND kind IN ('chat_user','user_message')",
                params![scope, from], |row| Ok((row.get(0)?, row.get(1)?)))?;
            if !found || latest != Some(latest_user) { return Ok(false); }
            // Preserve superseded events outside the visible transcript and FTS.
            // Session deletion clears owner-bound msg_admission records.
            tx.execute(
                "INSERT INTO kv(key,value_json,updated_at_ms)
                 SELECT ?3 || seq, json_object('conversation_id',?1,'seq',seq,'kind',kind,
                     'payload',json(payload_json),'created_at_ms',created_at_ms),?4
                 FROM events WHERE scope=?1 AND seq>=?2",
                params![scope,from,format!("msg_admission:{scope}:superseded:"),now_ms()])?;
            truncate(tx, scope, from)?;
            store.append_event(scope, "chat_user", payload, 50_000)?;
            Ok(true)
        })
    }

    /// Publish the prepared operation and its rewind together, so retries never
    /// truncate the replacement turn after a partial write.
    pub fn prepare_resend(
        &self,
        scope: &str,
        from: Option<HistoryBoundary<'_>>,
        operation_key: &str,
        latest_key: &str,
        prepared: Value,
    ) -> Result<Value, StoreError> {
        self.run_write_tx(|tx| {
            if let Some(raw) = tx
                .query_row(
                    "SELECT value_json FROM kv WHERE key=?1",
                    [operation_key],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
            {
                return Ok(serde_json::from_str(&raw)?);
            }
            if let Some(boundary) = from {
                truncate(tx, scope, boundary.resolve_for_rewind(tx, scope)?)?;
            }
            let raw = serde_json::to_string(&prepared)?;
            for key in [operation_key, latest_key] {
                tx.execute(
                    "INSERT INTO kv(key,value_json,updated_at_ms) VALUES (?1,?2,?3)
                            ON CONFLICT(key) DO UPDATE SET value_json=excluded.value_json,
                            updated_at_ms=excluded.updated_at_ms",
                    params![key, raw, now_ms()],
                )?;
            }
            Ok(prepared)
        })
    }
}

fn truncate(tx: &Transaction<'_>, scope: &str, from_seq: i64) -> Result<usize, StoreError> {
    trim_model_history(tx, scope, scope, from_seq)?;
    let deleted = tx.execute(
        "DELETE FROM events WHERE scope = ?1 AND seq >= ?2",
        params![scope, from_seq],
    )?;
    tx.execute(
        "DELETE FROM events_fts WHERE scope_id = ?1 AND CAST(seq AS INTEGER) >= ?2",
        params![scope, from_seq],
    )?;
    if deleted > 0 {
        let proj_scope = Store::conversation_projection_scope(scope);
        tx.execute("DELETE FROM events WHERE scope = ?1", params![proj_scope])?;
        tx.execute(
            "DELETE FROM events_fts WHERE scope_id = ?1",
            params![proj_scope],
        )?;
        tx.execute(
            "DELETE FROM kv WHERE key = ?1",
            params![format!("current_run:{scope}")],
        )?;
        // A reader of the removed suffix must reload the retained prefix.
        // Window clients observe the maximum of history and projection cursors.
        // Invalidate both in the same transaction even if the projection is
        // ahead of history. Cursor zero still reads the full retained prefix.
        tx.execute(
            "UPDATE event_watermarks SET min_retained_seq=max_seq+2, max_seq=max_seq+1
             WHERE scope IN (?1,?2)",
            params![scope, proj_scope],
        )?;
    }
    Ok(deleted)
}

/// Locate the edited turn in the original model history. Keep its full prefix
/// (including media, tool results and provider continuations). Walking back from
/// the newest turn distinguishes repeated prompts. An unavailable compacted
/// boundary aborts the surrounding transaction before any changes are committed.
fn trim_model_history(
    conn: &Connection,
    source: &str,
    dest: &str,
    from: i64,
) -> Result<(), StoreError> {
    let key = format!("session_state:{dest}");
    let Some(raw) = conn
        .query_row("SELECT value_json FROM kv WHERE key=?1", [&key], |r| {
            r.get::<_, String>(0)
        })
        .optional()?
    else {
        return Ok(());
    };
    let mut state: Value = serde_json::from_str(&raw)?;
    let Some(history) = state.get_mut("history").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let cut = retained_history_len(conn, source, from, history)?;
    if cut == history.len() {
        return Ok(());
    }
    history.truncate(cut);
    conn.execute(
        "UPDATE kv SET value_json=?2,updated_at_ms=?3 WHERE key=?1",
        params![key, serde_json::to_string(&state)?, now_ms()],
    )?;
    Ok(())
}

fn retained_history_len(
    conn: &Connection,
    source: &str,
    from: i64,
    history: &[Value],
) -> Result<usize, StoreError> {
    if history.is_empty() {
        return Ok(0);
    }
    let first_removed: Option<String> = conn
        .query_row(
            "SELECT kind FROM events WHERE scope=?1 AND seq>=?2 AND kind IN
         ('user_message','chat_user','assistant_message','chat_assistant','turn_completed')
         ORDER BY seq LIMIT 1",
            params![source, from],
            |r| r.get(0),
        )
        .optional()?;
    let Some(kind) = first_removed else {
        return Ok(history.len());
    };
    let previous: Option<String> = conn
        .query_row(
            "SELECT kind FROM events WHERE scope=?1 AND seq<?2 AND kind IN
         ('user_message','chat_user','assistant_message','chat_assistant','turn_completed')
         ORDER BY seq DESC LIMIT 1",
            params![source, from],
            |r| r.get(0),
        )
        .optional()?;
    let has_compaction: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE scope=?1 AND kind='compaction')",
            [source],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
        != 0;
    if previous.is_none() {
        let earliest: Option<i64> = conn
            .query_row(
                "SELECT min_retained_seq FROM event_watermarks WHERE scope=?1",
                [source],
                |row| row.get(0),
            )
            .optional()?;
        if earliest == Some(1) || !has_compaction {
            return Ok(0);
        }
    }
    // turn_completed and chat_assistant can describe the same reply.
    let keep_user = !matches!(kind.as_str(), "chat_user" | "user_message")
        && matches!(previous.as_deref(), Some("chat_user" | "user_message"));
    let mut stmt = conn.prepare(
        "SELECT seq, COALESCE(json_extract(payload_json,'$.content'),json_extract(payload_json,'$.text'),'')
         FROM events WHERE scope=?1 AND kind IN ('user_message','chat_user') ORDER BY seq DESC")?;
    let mut rows = stmt.query([source])?;
    let mut end = history.len();
    let mut boundary = None;
    while let Some(row) = rows.next()? {
        let seq: i64 = row.get(0)?;
        if seq < from && !keep_user && boundary.is_none() {
            break;
        }
        let prompt: String = row.get(1)?;
        let Some(index) = history[..end]
            .iter()
            .rposition(|message| matches_prompt(message, &prompt))
        else {
            if seq >= from {
                // A failed or cancelled later user turn can exist in `events` without
                // ever reaching persisted `session_state.history`; skip it instead of
                // aborting the edit/rewind.
                continue;
            }
            return Err(StoreError::Other(
                "edit point is unavailable in the saved model history".into(),
            ));
        };
        // Verify the nearest surviving user turn as well. A failed repeated prompt
        // can exist in the transcript without ever reaching persisted model history.
        if seq < from && !keep_user {
            break;
        }
        end = index;
        if seq < from {
            boundary = Some(index + 1);
            break;
        }
        boundary = Some(index);
    }
    match boundary {
        Some(cut) => Ok(cut),
        None if previous.is_some() => Ok(history.len()),
        None if !has_compaction => Ok(0),
        None => Err(StoreError::Other("missing model history boundary".into())),
    }
}

fn matches_prompt(message: &Value, prompt: &str) -> bool {
    message["role"] == "user"
        && message["content"].as_str().is_some_and(|text| {
            text == prompt
                || text
                    .strip_prefix(prompt.trim_end())
                    .is_some_and(|tail| tail.starts_with("\n\n["))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rc1_rc2_truncate_skips_unpersisted_failed_turn_and_cleans_projection_and_active_run() {
        let store = Store::open_in_memory().unwrap();
        let scope = "conv-rc12";
        let u1 = store
            .append_event(scope, "user_message", json!({"id": "m1", "content": "turn 1"}), 100)
            .unwrap();
        let _a1 = store
            .append_event(scope, "assistant_message", json!({"id": "a1", "content": "reply 1"}), 100)
            .unwrap();
        // Turn 2 failed before reaching session_state.history
        let u2 = store
            .append_event(scope, "user_message", json!({"id": "m2", "content": "failed turn 2"}), 100)
            .unwrap();
        store
            .set_kv(
                &format!("session_state:{scope}"),
                &json!({
                    "history": [
                        {"role": "user", "content": "turn 1"},
                        {"role": "assistant", "content": "reply 1"}
                    ]
                }),
            )
            .unwrap();
        let proj_scope = Store::conversation_projection_scope(scope);
        store
            .append_event(&proj_scope, "projection", json!({"stale": true}), 100)
            .unwrap();
        store
            .set_kv(&format!("current_run:{scope}"), &json!({"run_id": "r1", "status": "running"}))
            .unwrap();

        // Editing turn 2 (which never persisted to session_state.history) must succeed
        // and preserve turn 1 in model history while cleaning projection events & current_run.
        let removed = store.truncate_events_from(scope, u2.seq).unwrap();
        assert_eq!(removed, 1);
        let state = store.get_kv(&format!("session_state:{scope}")).unwrap().unwrap();
        assert_eq!(state["history"].as_array().unwrap().len(), 2);
        assert!(store.read_event_range(&proj_scope, 1, 10).unwrap().is_empty());
        assert!(store.get_kv(&format!("current_run:{scope}")).unwrap().is_none());

        // Repeated edits of turn 1 must also succeed cleanly.
        let removed_t1 = store.truncate_events_from(scope, u1.seq).unwrap();
        assert_eq!(removed_t1, 2);
        let state_after = store.get_kv(&format!("session_state:{scope}")).unwrap().unwrap();
        assert!(state_after["history"].as_array().unwrap().is_empty());

        let u1_retry = store
            .append_event(scope, "user_message", json!({"id": "m1b", "content": "turn 1 v2"}), 100)
            .unwrap();
        store
            .set_kv(
                &format!("session_state:{scope}"),
                &json!({"history": [{"role": "user", "content": "turn 1 v2"}]}),
            )
            .unwrap();
        let removed_t1_again = store.truncate_events_from(scope, u1_retry.seq).unwrap();
        assert_eq!(removed_t1_again, 1);
        let state_after_2 = store.get_kv(&format!("session_state:{scope}")).unwrap().unwrap();
        assert!(state_after_2["history"].as_array().unwrap().is_empty());
    }

    #[test]
    fn paired_history_uses_only_the_retained_accepted_request_and_never_rewrites_it() {
        let store = Store::open_in_memory().unwrap();
        let prompt = "Which receipt?";
        let request = json!({"conversationId":"c","submission_id":"run","user_message_id":"u",
            "assistant_message_id":"a","expected_host_id":"host","client_id":"client",
            "content":prompt,"messages":[{"role":"user","content":prompt}]});
        let receipt = json!({"phase":"admitted","identity":{"conversation_id":"c","submission_id":"run",
            "user_message_id":"u","assistant_message_id":"a","client_id":"client","source_host_id":"host"},
            "request_digest":"digest","admission":{"identity":{"run_id":"run","assistant_message_id":"a","conversation_id":"c"}}});
        let reply = json!({"id":"a","message_id":"a","run_id":"run","role":"assistant","content":"R7"});
        store.append_event("c", "assistant_message", reply.clone(), 20).unwrap();
        store.set_kv("remote_sub_req:c:run", &request).unwrap();
        store.set_kv("remote_sub_receipt:c:run", &receipt).unwrap();
        assert!(store.recovered_paired_inputs("c").unwrap().is_empty());
        store.set_kv("remote_sub_req_digest:c:digest", &request).unwrap();
        let recovered = store.recovered_paired_inputs("c").unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].1["content"], prompt);
        assert_eq!(store.latest_event_sequence("c").unwrap(), 1);
        let mut mismatch = receipt.clone();
        mismatch["admission"]["identity"]["conversation_id"] = json!("other");
        store.set_kv("remote_sub_receipt:c:run", &mismatch).unwrap();
        assert!(store.recovered_paired_inputs("c").unwrap().is_empty());
        store.set_kv("remote_sub_receipt:c:run", &receipt).unwrap();
        store.set_kv("msg_admission:c:u", &json!({"seq":2})).unwrap();
        assert!(store.recovered_paired_inputs("c").unwrap().is_empty());
        store.delete_kv("msg_admission:c:u").unwrap();
        store.set_kv("msg_admission:c:superseded:9", &json!({"conversation_id":"c","payload":{"id":"u"}})).unwrap();
        assert!(store.recovered_paired_inputs("c").unwrap().is_empty());
        store.delete_kv("msg_admission:c:superseded:9").unwrap();
        store.append_event("c", "assistant_message", reply, 20).unwrap();
        assert!(store.recovered_paired_inputs("c").unwrap().is_empty());
        store.truncate_events_from("c", 2).unwrap();
        assert_eq!(store.recovered_paired_inputs("c").unwrap().len(), 1);
        store.truncate_at("c", HistoryBoundary::Message("u"), false).unwrap();
        assert!(store.recovered_paired_inputs("c").unwrap().is_empty());
        assert!(store.get_kv("remote_sub_req:c:run").unwrap().is_some());
    }
}
