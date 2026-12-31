// SPDX-License-Identifier: AGPL-3.0-only
//! Transactional session branching, rewinding and idempotent resend preparation.

use super::{query_json_opt, upsert_kv_raw, Store, StoreError};
use nola_types::{now_ms, Session};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde_json::Value;

macro_rules! visible_turn_kinds {
    () => {
        "('user_message','chat_user','assistant_message','chat_assistant','turn_completed','messaging_inbound','messaging_outbound')"
    };
}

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
                concat!(
                    "SELECT seq FROM events WHERE scope=?1 AND kind IN ",
                    visible_turn_kinds!(),
                    " AND LOWER(COALESCE(NULLIF(COALESCE(json_extract(payload_json,'$.id'),
                     json_extract(payload_json,'$.message_id')),''),'msg-' || seq))=LOWER(?2)
                     ORDER BY seq LIMIT 1"
                ),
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
    // No local conversation needs the expensive paired-input JSON joins.
    let paired: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM kv WHERE key >= ?1 AND key < ?2)",
        params![format!("remote_sub_req:{scope}:"), format!("remote_sub_req:{scope};")],
        |row| row.get(0),
    )?;
    if !paired { return Ok(Vec::new()); }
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
    let mut visible = conn.prepare_cached(concat!(
        "SELECT seq, kind, payload_json FROM events WHERE scope=?1 AND kind IN ",
        visible_turn_kinds!(),
        " ORDER BY seq"
    ))?;
    let mut visible_rows = visible.query([scope])?;
    while let Some(row) = visible_rows.next()? {
        let payload: Value = serde_json::from_str(&row.get::<_, String>(2)?)?;
        let kind = row.get::<_, String>(1)?;
        let is_user = matches!(kind.as_str(), "user_message" | "chat_user" | "messaging_inbound");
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

/// Derived in memory only. Never cache message bodies or attachment data.
pub struct TranscriptIndex {
    pub message_count: usize,
    pub estimated_tokens: u64,
    /// Projected zero-based ordinal and the first event of that turn.
    pub turns: Vec<(usize, i64)>,
}

type Revision = (i64, i64);
pub(super) type TranscriptIndexes =
    std::collections::VecDeque<(String, Revision, std::sync::Arc<TranscriptIndex>)>;

fn digest_revision_words(words: &[i64]) -> (i64, i64) {
    let mut bytes = Vec::with_capacity(words.len() * 8);
    for &w in words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    let hex = nola_types::sha256_hex(&bytes);
    let hi = u64::from_str_radix(&hex[0..16], 16).unwrap_or(0) as i64;
    let lo = u64::from_str_radix(&hex[16..32], 16).unwrap_or(0) as i64;
    (hi, lo)
}

impl Store {
    /// Per-scope snapshot-consistent revision stamp executed on the WAL reader pool.
    /// Captures `event_watermarks`, `events` (`COUNT`, `MAX(seq)`, `MAX(created_at_ms)`),
    /// and paired-input / tombstone / admission `kv` metadata strictly for `scope` so writes
    /// to unrelated conversations or KV keys never thrash this scope's `TranscriptIndex`.
    pub fn transcript_scope_revision(&self, scope: &str) -> Result<(i64, i64), StoreError> {
        self.with_read_conn(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT
                    COALESCE((SELECT min_retained_seq FROM event_watermarks WHERE scope = ?1), 0),
                    COALESCE((SELECT max_seq FROM event_watermarks WHERE scope = ?1), 0),
                    COALESCE((SELECT COUNT(*) FROM events WHERE scope = ?1), 0),
                    COALESCE((SELECT MAX(seq) FROM events WHERE scope = ?1), 0),
                    COALESCE((SELECT MAX(created_at_ms) FROM events WHERE scope = ?1), 0),
                    COALESCE((SELECT COUNT(*) FROM kv
                              WHERE (key >= ?2 AND key < ?3)
                                 OR (key >= ?4 AND key < ?5)
                                 OR (key >= ?6 AND key < ?7)
                                 OR (key >= ?8 AND key < ?9)
                                 OR key = ?10), 0),
                    COALESCE((SELECT MAX(updated_at_ms) FROM kv
                              WHERE (key >= ?2 AND key < ?3)
                                 OR (key >= ?4 AND key < ?5)
                                 OR (key >= ?6 AND key < ?7)
                                 OR (key >= ?8 AND key < ?9)
                                 OR key = ?10), 0)",
            )?;
            let words: [i64; 7] = stmt.query_row(
                params![
                    scope,
                    format!("remote_sub_req:{scope}:"),
                    format!("remote_sub_req:{scope};"),
                    format!("remote_sub_receipt:{scope}:"),
                    format!("remote_sub_receipt:{scope};"),
                    format!("remote_sub_req_digest:{scope}:"),
                    format!("remote_sub_req_digest:{scope};"),
                    format!("msg_admission:{scope}:"),
                    format!("msg_admission:{scope};"),
                    format!("conversation_tombstone:{scope}"),
                ],
                |row| {
                    Ok([
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ])
                },
            )?;
            Ok(digest_revision_words(&words))
        })
    }

    pub fn transcript_index(&self, scope: &str, revision: (i64, i64)) -> Option<std::sync::Arc<TranscriptIndex>> {
        let mut cache = self.transcript_indexes.lock().ok()?;
        let pos = cache
            .iter()
            .position(|(id, stamp, _)| id == scope && *stamp == revision)?;
        let entry = cache.remove(pos)?;
        let index = entry.2.clone();
        cache.push_front(entry);
        Some(index)
    }

    pub fn remember_transcript(&self, scope: &str, revision: (i64, i64), index: TranscriptIndex) {
        if index.turns.len() > 50_000 { return; }
        if let Ok(mut cache) = self.transcript_indexes.lock() {
            cache.retain(|(id, _, _)| id != scope);
            cache.truncate(255);
            cache.push_front((scope.to_owned(), revision, std::sync::Arc::new(index)));
        }
    }

    /// Only events used by the message projection. Raw event APIs remain unfiltered.
    pub fn transcript_events(&self, scope: &str, first: i64, last: i64) -> Result<Vec<super::StoredEvent>, StoreError> {
        self.with_read_conn(|conn| super::query_events(conn,
            "SELECT scope, seq, kind, payload_json, created_at_ms FROM events
             WHERE scope=?1 AND seq BETWEEN ?2 AND ?3
               AND kind IN ('user_message','chat_user','assistant_message','chat_assistant',
                            'messaging_inbound','messaging_outbound',
                            'turn_completed','tool_started','tool_finished','turn_failed','run_error')
             ORDER BY seq", params![scope, first, last]))
    }


    pub fn recovered_paired_inputs(&self, scope: &str) -> Result<Vec<(i64, Value)>, StoreError> {
        self.with_read_conn(|conn| recovered_paired_inputs(conn, scope))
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
            for prefix in ["session_state", "conv_knowledge"] {
                tx.execute("INSERT INTO kv(key,value_json,updated_at_ms)
                            SELECT ?2,value_json,updated_at_ms FROM kv WHERE key=?1",
                           params![format!("{prefix}:{source}"), format!("{prefix}:{}", dest.id)])?;
            }
            if let Ok((raw_meta, updated_ms)) = tx.query_row(
                "SELECT value_json, updated_at_ms FROM kv WHERE key=?1",
                params![format!("conv_meta:{source}")],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            ) {
                let cleaned = match serde_json::from_str::<Value>(&raw_meta) {
                    Ok(mut v) => {
                        if let Some(obj) = v.as_object_mut() {
                            if obj.get("origin").and_then(Value::as_str).is_some_and(|o| o.eq_ignore_ascii_case("automation")) {
                                obj.remove("origin");
                            }
                            obj.remove("automationId");
                            obj.remove("automation_id");
                        }
                        v.to_string()
                    }
                    Err(_) => raw_meta,
                };
                tx.execute(
                    "INSERT INTO kv(key,value_json,updated_at_ms) VALUES (?1,?2,?3)",
                    params![format!("conv_meta:{}", dest.id), cleaned, updated_ms],
                )?;
            }
            super::agent_sessions::branch(tx, source, &dest.id, last)?;
            super::resources::branch_question_files(tx, source, &dest.id)?;
            if let Some(from) = last.checked_add(1) {
                trim_model_history(tx, source, &dest.id, from)?;
            }
            Store::bump_conversations_projection_tx(tx, "session_upserted", &dest.id, dest.updated_at_ms)?;
            Ok(())
        })
    }

    /// Delete the turn at `boundary` and everything after it; `keep` leaves that turn.
    pub fn truncate_at(
        &self,
        scope: &str,
        boundary: HistoryBoundary<'_>,
        keep: bool,
    ) -> Result<(i64, usize), StoreError> {
        self.run_write_tx(|tx| {
            let seq = if keep { boundary.resolve(tx, scope)? } else { boundary.resolve_for_rewind(tx, scope)? };
            let from = if keep { seq.saturating_add(1) } else { seq };
            Ok((from, truncate(tx, scope, from, &Value::Null)?))
        })
    }

    /// Capture both the requested edit point and the latest user sequence for a stale-edit check.
    /// What the user wrote last in any chat, newest first.
    pub fn recent_user_texts(&self, limit: usize) -> Result<Vec<String>, StoreError> {
        self.with_read_conn(|conn| super::query_vec(conn,
            &format!("WITH recent AS (SELECT id FROM sessions WHERE {SESSION_FILTER} ORDER BY updated_at_ms DESC LIMIT 40)
                 SELECT COALESCE(json_extract(payload_json,'$.content'),json_extract(payload_json,'$.text'),'')
                 FROM recent JOIN events ON events.scope=recent.id AND events.kind IN ('chat_user','user_message')
                 ORDER BY events.created_at_ms DESC, events.seq DESC LIMIT ?1", SESSION_FILTER = super::SESSION_FILTER),
            params![limit as i64, true, true, false], |row| row.get::<_, String>(0)))
    }

    pub fn user_turn_for_edit(&self, scope: &str, seq: Option<i64>) -> Result<Option<(i64, i64, String)>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn.query_row(
                "WITH users AS (SELECT seq, payload_json FROM events WHERE scope=?1 AND kind IN ('chat_user','user_message'))
                 SELECT seq,(SELECT MAX(seq) FROM users),COALESCE(json_extract(payload_json,'$.content'),json_extract(payload_json,'$.text'),'')
                 FROM users WHERE ?2 IS NULL OR seq=?2 ORDER BY seq DESC LIMIT 1",
                params![scope,seq], |row| Ok((row.get(0)?,row.get(1)?,row.get(2)?))).optional()?)
        })
    }

    /// A paired client knows its turns by run, not by sequence. `None` when the first run is
    /// not here, or when somebody asked something after the last one.
    pub fn turns_between_runs(&self, scope: &str, from: &str, latest: &str) -> Result<Option<(i64, i64)>, StoreError> {
        let (first, last, last_known): (Option<i64>, Option<i64>, Option<i64>) = self.with_read_conn(|conn| Ok(conn.query_row(
            "SELECT min(CASE WHEN json_extract(payload_json,'$.run_id')=?2 THEN seq END), max(seq),
                    max(CASE WHEN json_extract(payload_json,'$.run_id')=?3 THEN seq END)
             FROM events WHERE scope=?1 AND kind IN ('chat_user','user_message')",
            params![scope, from, latest], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?))?;
        Ok(first.zip(last.filter(|_| last == last_known)))
    }

    /// Whether the question at `from` is still there and `latest` is still the last one.
    pub fn is_last_question(&self, scope: &str, from: i64, latest: i64) -> Result<bool, StoreError> {
        let (found, last): (bool, Option<i64>) = self.with_read_conn(|conn| question_bounds(conn, scope, from))?;
        Ok(found && last == Some(latest))
    }

    /// Check an edit and keep it under its run. The old turns stay where they are until
    /// `StoreTx::cut_for_edit`, so an edit that never starts costs nothing.
    pub fn prepare_edit(&self, scope: &str, from: HistoryBoundary<'_>, run: &str, mut prepared: Value) -> Result<Value, StoreError> {
        self.with_write_tx(|write| {
            if let Some(previous) = write.snapshot().prepared_edit(Some(scope), Some(run))? {
                // A retry must never move the cut past newer messages or
                // let another conversation take over this operation.
                if previous["input"] != prepared["input"] {
                    return Err(StoreError::Conflict("submission_conflict".into()));
                }
                return Ok(previous);
            }
            // A completed ordinary send has no prepared edit. Its ID is still
            // spent, including when it belongs to a different conversation.
            if write.snapshot().has_admitted_run(run)? {
                return Err(StoreError::Conflict("submission_conflict".into()));
            }
            let tx = write.tx;
            let input = &prepared["input"];
            let seq = from.resolve_for_rewind(tx, scope)?;
            let question: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM events WHERE scope=?1 AND seq=?2 AND kind IN ('chat_user','user_message','messaging_inbound'))",
                params![scope,seq], |row| row.get(0))?;
            if !question {
                // A reconstructed paired question shares the reply's sequence.
                let recovered = match from {
                    HistoryBoundary::Message(id) => recovered_paired_inputs(tx, scope)?.iter()
                        .any(|(n, row)| *n == seq && row["id"].as_str() == Some(id)),
                    HistoryBoundary::Sequence(_) => false,
                };
                if !recovered { return Err(StoreError::Conflict("revision_conflict".into())); }
            }
            if let Some(id) = input["message_id"].as_str().filter(|_| matches!(from, HistoryBoundary::Sequence(_))) {
                if HistoryBoundary::Message(id).resolve_for_rewind(tx, scope)? != seq {
                    return Err(StoreError::Conflict("revision_conflict".into()));
                }
            }
            check_edit_revision(tx, scope, input)?;
            let from = seq;
            let runs: Vec<String> = tx.prepare(
                concat!("SELECT json_extract(payload_json,'$.run_id') AS run FROM events WHERE scope=?1 AND seq>=?2 AND run IS NOT NULL
                 AND kind IN ", visible_turn_kinds!(), " GROUP BY run ORDER BY min(seq)"))?
                .query_map(params![scope, from], |row| row.get(0))?.collect::<Result<_, _>>()?;
            prepared["rewind"] = serde_json::json!({"from_seq": from, "last_seq": last_turn(tx, scope)?, "runs": runs});
            let raw = serde_json::to_string(&prepared)?;
            for key in [format!("prepared_in_place_resend_op:{run}"), format!("prepared_in_place_resend:{scope}")] {
                upsert_kv_raw(tx, &key, &raw, now_ms())?;
            }
            Ok(prepared)
        })
    }
}

impl super::StoreSnapshot<'_> {
    /// Check the indexed keys without reading a potentially large terminal response.
    pub fn has_admitted_run(&self, run: &str) -> Result<bool, StoreError> {
        Ok(self.0.tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM kv WHERE key IN (?1,?2))",
            params![format!("run_identity:{run}"),format!("run_terminal:{run}")],
            |row| row.get(0),
        )?)
    }

    /// An explicit operation always selects that record, never the latest edit.
    pub fn prepared_edit(&self, scope: Option<&str>, run: Option<&str>) -> Result<Option<Value>, StoreError> {
        let key = match (run, scope) {
            (Some(id), _) => format!("prepared_in_place_resend_op:{id}"),
            (_, Some(id)) => format!("prepared_in_place_resend:{id}"),
            _ => return Ok(None),
        };
        let Some(saved) = self.get_kv(&key)? else { return Ok(None) };
        if scope.is_some_and(|id| saved["conversation_id"] != id) || run.is_some_and(|id| saved["run_id"] != id) {
            return Err(StoreError::Conflict("submission_conflict".into()));
        }
        Ok(Some(saved))
    }
}

impl super::StoreTx<'_> {
    /// Take out the turns from `from` on. Monotonic user sequences reject stale windows and
    /// repeated submissions of the same edit.
    pub fn take_out_turns(&self, scope: &str, from: i64, latest_user: i64) -> Result<bool, StoreError> {
        self.take_out_turns_with(scope, from, latest_user, |_| Ok(()))
    }

    /// Invoke the hook only after verifying the edit and before removing its old messages.
    pub fn take_out_turns_with(
        &self, scope: &str, from: i64, latest_user: i64,
        before_cut: impl FnOnce(i64) -> Result<(), StoreError>,
    ) -> Result<bool, StoreError> {
        self.replace_turns_with(scope, from, latest_user, &Value::Null, before_cut)
    }

    /// Keep any verified originals that are still attached to the replacement.
    pub fn replace_turns_with(
        &self, scope: &str, from: i64, latest_user: i64, replacement: &Value,
        before_cut: impl FnOnce(i64) -> Result<(), StoreError>,
    ) -> Result<bool, StoreError> {
        let (found, latest) = question_bounds(self.tx, scope, from)?;
        if !found || latest != Some(latest_user) { return Ok(false); }
        before_cut(from)?;
        // Preserve superseded events outside the visible transcript and FTS.
        // Session deletion clears owner-bound msg_admission records.
        self.tx.execute(
            "INSERT INTO kv(key,value_json,updated_at_ms)
             SELECT ?3 || seq, json_object('conversation_id',?1,'seq',seq,'kind',kind,
                 'payload',json(payload_json),'created_at_ms',created_at_ms),?4
             FROM events WHERE scope=?1 AND seq>=?2",
            params![scope,from,format!("msg_admission:{scope}:superseded:"),now_ms()])?;
        truncate(self.tx, scope, from, replacement)?;
        Ok(true)
    }

    /// The run of an edit begins: what it replaces leaves in the same write.
    pub fn cut_for_edit(&self, scope: &str, run: &str) -> Result<(), StoreError> {
        self.cut_for_edit_with(scope, run, |_| Ok(()))
    }

    /// Invoke the hook only after verifying the edit and before removing its old messages.
    pub fn cut_for_edit_with(
        &self, scope: &str, run: &str,
        before_cut: impl FnOnce(i64) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        self.cut_prepared_edit(scope, run, |from, _| before_cut(from))
    }

    /// Verify the exact submission in the same transaction that removes old turns.
    pub fn cut_prepared_edit(
        &self, scope: &str, run: &str,
        before_cut: impl FnOnce(i64, &Value) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let Some(mut prepared) = self.snapshot().prepared_edit(Some(scope), Some(run))?
            .filter(|record| record["rewind"].is_object()) else { return Ok(()) };
        let rewind = &prepared["rewind"];
        check_edit_revision(self.tx, scope, &prepared["input"])?;
        if rewind["last_seq"].as_i64() != last_turn(self.tx, scope)? {
            return Err(StoreError::Conflict("revision_conflict".into()));
        }
        let from = rewind["from_seq"].as_i64().ok_or_else(|| StoreError::Other("invalid_edit_boundary".into()))?;
        before_cut(from, &prepared)?;
        prepared["rewind"] = Value::Null;
        truncate(self.tx, scope, from, &Value::Null)?;
        self.set_kv(&format!("prepared_in_place_resend_op:{run}"), &prepared)?;
        self.set_kv(&format!("prepared_in_place_resend:{scope}"), &prepared)
    }
}

fn check_edit_revision(tx: &Transaction<'_>, scope: &str, input: &Value) -> Result<(), StoreError> {
    let stale = |expected: &Value, current| !expected.is_null() && expected.as_i64() != Some(current);
    if stale(&input["expected_message_revision"], nola_types::STORED_MESSAGE_REVISION) {
        return Err(StoreError::Conflict("revision_conflict".into()));
    }
    if !input["expected_revision"].is_null() {
        let meta: Option<Value> = query_json_opt(tx, "SELECT value_json FROM kv WHERE key=?1", [format!("conv_meta:{scope}")])?;
        if stale(&input["expected_revision"], nola_types::session_revision(&meta.unwrap_or_default())) {
            return Err(StoreError::Conflict("revision_conflict".into()));
        }
    }
    Ok(())
}

fn question_bounds(conn: &Connection, scope: &str, from: i64) -> Result<(bool, Option<i64>), StoreError> {
    Ok(conn.query_row(
        "SELECT count(CASE WHEN seq=?2 THEN 1 END)>0, max(seq) FROM events
         WHERE scope=?1 AND kind IN ('chat_user','user_message')",
        params![scope, from], |row| Ok((row.get(0)?, row.get(1)?)))?)
}

fn last_turn(tx: &Transaction<'_>, scope: &str) -> Result<Option<i64>, StoreError> {
    Ok(tx.query_row(concat!("SELECT max(seq) FROM events WHERE scope=?1 AND kind IN ", visible_turn_kinds!()), [scope], |row| row.get(0))?)
}

fn truncate(tx: &Transaction<'_>, scope: &str, from_seq: i64, replacement: &Value) -> Result<usize, StoreError> {
    trim_model_history(tx, scope, scope, from_seq)?;
    super::resources::archive_question_files(tx, scope, from_seq, replacement)?;
    let deleted = tx.execute(
        "DELETE FROM events WHERE scope = ?1 AND seq >= ?2",
        params![scope, from_seq],
    )?;
    tx.execute(
        "DELETE FROM events_fts WHERE scope_id = ?1 AND CAST(seq AS INTEGER) >= ?2",
        params![scope, from_seq],
    )?;
    if deleted > 0 {
        super::agent_sessions::cut(tx, scope, from_seq)?;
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
    let Some(mut state): Option<Value> =
        query_json_opt(conn, "SELECT value_json FROM kv WHERE key=?1", [&key])?
    else {
        return Ok(());
    };
    let Some(history) = state.get_mut("history").and_then(Value::as_array_mut) else {
        return Ok(());
    };
    let cut = retained_history_len(conn, source, from, history)?;
    if cut == history.len() {
        return Ok(());
    }
    history.truncate(cut);
    // Editing or branching must also discard the removed turns' private bodies.
    if let Some(docs) = state.get_mut("attachment_documents").and_then(Value::as_array_mut) {
        docs.retain(|doc| doc["history_index"].as_u64().is_some_and(|index| index < cut as u64));
    }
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
    let query_turn_kind = |sql: &str| -> Result<Option<String>, StoreError> {
        Ok(conn
            .query_row(sql, params![source, from], |r| r.get(0))
            .optional()?)
    };
    let Some(kind) = query_turn_kind(concat!(
        "SELECT kind FROM events WHERE scope=?1 AND seq>=?2 AND kind IN ",
        visible_turn_kinds!(),
        " ORDER BY seq LIMIT 1"
    ))? else {
        return Ok(history.len());
    };
    let previous = query_turn_kind(concat!(
        "SELECT kind FROM events WHERE scope=?1 AND seq<?2 AND kind IN ",
        visible_turn_kinds!(),
        " ORDER BY seq DESC LIMIT 1"
    ))?;
    let has_compaction: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM events
                WHERE scope = ?1
                  AND (kind = 'compaction_marker'
                       OR (kind = 'compacted' AND json_extract(payload_json, '$.summary_messages') > 0))
            )",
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
