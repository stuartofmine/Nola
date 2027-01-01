// SPDX-License-Identifier: AGPL-3.0-only
//! SQLite WAL + FTS5 unified store with per-scope event retention,
//! atomic `VACUUM INTO` backup, and generic typed business-module CRUD.

mod agent_sessions;
pub use agent_sessions::AgentSession;
mod changes;
pub use changes::ChangeSet;
mod remote;
pub use remote::ConversationSourceOwner;
pub mod organization;
mod resources;
mod session_history;
pub use session_history::{HistoryBoundary, TranscriptIndex};

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use nola_types::{now_ms, McpServerConfig, MemoryItem, Session, SessionEvent};
use rusqlite::{params, params_from_iter, Connection, OpenFlags, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Default maximum retained events per scope before oldest events in that scope are pruned.
pub const DEFAULT_MAX_EVENTS_PER_SCOPE: i64 = 10_000;
/// Global conversations list projection event scope shared across Daemon, CLI, TUI, and Web.
pub const CONVERSATIONS_PROJECTION_SCOPE: &str = "__proj__:__conversations__";
const CONVERSATIONS_PROJECTION_CAP: i64 = 50_000;
/// SQLite `PRAGMA application_id` identifying a Nola database ("NOLA" in ASCII).
pub const NOLA_SQLITE_APPLICATION_ID: u32 = 0x4E4F_4C41;
/// SQLite `PRAGMA user_version` for Nola v2 schema.
pub const NOLA_SQLITE_USER_VERSION: u32 = 2;

/// Stored transcript event alias matching `nola_types::SessionEvent`.
pub type StoredEvent = SessionEvent;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("service lock busy: {0}")]
    LockBusy(String),
    #[error("incompatible schema: {0}")]
    IncompatibleSchema(String),
    #[error("conflict: {0}")]
    Conflict(String),
    #[error("store error: {0}")]
    Other(String),
}

impl StoreError {
    pub fn is_missing_row(&self) -> bool {
        matches!(self, Self::Sqlite(rusqlite::Error::QueryReturnedNoRows))
    }
}

impl From<&StoreError> for nola_types::CanonicalError {
    fn from(err: &StoreError) -> Self {
        use nola_types::{CanonicalError, ErrorCategory as Cat, RecoveryAction};
        if let StoreError::Other(code) = err {
            if code == "conversation_busy" { return CanonicalError::from_code(code, "Conversation already has an active turn"); }
        }
        let (code, cat, msg) = match err {
            StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => ("not_found", Cat::NotFound, "Requested record was not found."),
            StoreError::Sqlite(_) => ("storage_error", Cat::Storage, "A local database error occurred."),
            StoreError::Io(_) => ("storage_io_error", Cat::Storage, "A local storage I/O error occurred."),
            StoreError::Json(_) => ("storage_serialization_error", Cat::Storage, "Stored data could not be decoded."),
            StoreError::Crypto(_) => ("storage_crypto_error", Cat::Storage, "Local encrypted vault operation failed."),
            StoreError::LockBusy(_) => ("storage_lock_busy", Cat::Conflict, "Another Nola process is currently using the database. Please retry shortly."),
            StoreError::IncompatibleSchema(_) => ("incompatible_schema", Cat::Validation, "The database schema is incompatible with this version of Nola."),
            StoreError::Conflict(_) => ("conflict", Cat::Conflict, "Record conflict."),
            StoreError::Other(_) => ("storage_error", Cat::Storage, "A local storage error occurred."),
        };
        let out = CanonicalError::new(code, cat, msg).with_debug_detail(err.to_string());
        match err {
            StoreError::LockBusy(_) => out.with_retryable(true).with_recovery_action(RecoveryAction::WaitAndRetry),
            StoreError::IncompatibleSchema(_) => out.with_recovery_action(RecoveryAction::None),
            _ => out,
        }
    }
}

impl From<StoreError> for nola_types::CanonicalError {
    fn from(err: StoreError) -> Self { Self::from(&err) }
}

/// Sync outbox/change-log record persisted in `sync_changes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncChangeRecord {
    pub id: String,
    pub scope: String,
    pub entity_kind: String,
    pub entity_id: String,
    pub payload_json: String,
    pub created_at_ms: i64,
    pub resolved: bool,
}

/// Document chunk input/storage record persisted in `doc_chunks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocChunkRecord {
    pub id: String,
    pub source_id: String,
    pub path: String,
    pub chunk_index: i64,
    pub content: String,
    pub sha256: String,
    pub updated_at_ms: i64,
}

/// What the index holds of one document. `stamp` changes with the document, and `note`
/// says why a part of it is missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDocument {
    pub path: String,
    pub stamp: String,
    pub chunks: i64,
    pub note: Option<String>,
}

/// Ranked document chunk hit returned by `Store::search_doc_chunks`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DocChunkHit {
    pub id: String,
    pub source_id: String,
    pub path: String,
    pub chunk_index: i64,
    pub content: String,
    pub sha256: String,
    pub updated_at_ms: i64,
    pub score: f64,
}

/// Indexed source file metadata stored in `code_files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeFileRow {
    pub workspace_root: String,
    pub rel_path: String,
    pub sha256: String,
    pub language: String,
    pub line_count: i64,
    pub updated_at_ms: i64,
}

/// Indexed AST symbol stored in `code_symbols` / `code_symbols_fts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeSymbolRow {
    pub id: String,
    pub workspace_root: String,
    pub rel_path: String,
    pub name: String,
    pub qualified_name: String,
    pub kind: String,
    pub language: String,
    pub start_line: i64,
    pub end_line: i64,
    pub signature: String,
}

/// Directed symbol reference / call-graph edge stored in `code_edges`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeEdgeRow {
    pub workspace_root: String,
    pub from_symbol: String,
    pub to_symbol: String,
    pub rel_path: String,
    pub line: i64,
    pub edge_kind: String,
}

/// Summary counts for a workspace's SQLite code index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeIndexStats {
    pub file_count: i64,
    pub symbol_count: i64,
    pub edge_count: i64,
    pub last_updated_at_ms: Option<i64>,
}

/// Result of reading events after a cursor in a specific scope.
#[derive(Debug, Clone, PartialEq)]
pub enum EventPage {
    /// Contiguous ordered events strictly after `after_seq`.
    Events(Vec<SessionEvent>),
    /// Requested cursor fell behind per-scope retention watermark; client MUST resync.
    ResyncRequired {
        earliest_retained_seq: i64,
        latest_seq: i64,
    },
}

/// Scoped handle for executing multiple `Store` operations inside a single
/// `BEGIN IMMEDIATE ... COMMIT` transaction.
pub struct StoreTx<'a> {
    tx: &'a rusqlite::Transaction<'a>,
}

/// Read-only view of related session records at one WAL snapshot.
pub struct StoreSnapshot<'a>(StoreTx<'a>);

impl StoreSnapshot<'_> {
    pub fn is_root_conversation(&self, id: &str) -> Result<bool, StoreError> {
        self.0.is_root_conversation(id)
    }

    pub fn conversation_scope(&self, id: &str) -> Result<crate::conversation_access::Scope, StoreError> {
        self.0.conversation_scope(id)
    }

    pub fn get_kv(&self, key: &str) -> Result<Option<Value>, StoreError> {
        self.0.get_kv(key)
    }

    /// Conversation headers need only IDs; connector state can contain large cached documents.
    pub fn active_source_ids(&self) -> Result<Vec<String>, StoreError> {
        query_vec(self.0.tx,
            "SELECT id FROM module_records WHERE kind='data_source' AND json_extract(json, '$.deleted_at_ms') IS NULL",
            [], |row| row.get(0))
    }

    /// Fetch an exact set by primary key without materializing unrelated records.
    pub fn module_records_by_ids(&self, kind: &str, ids: &[&str]) -> Result<Vec<(String, Value)>, StoreError> {
        if ids.is_empty() { return Ok(Vec::new()); }
        let rows = query_vec(self.0.tx,
            "SELECT id, json FROM module_records WHERE kind = ?1 AND id IN (SELECT value FROM json_each(?2))",
            params![kind, serde_json::to_string(ids)?], row_to_string_pair)?;
        rows.into_iter().map(|(id, raw)| Ok((id, serde_json::from_str(&raw)?))).collect()
    }

    /// Unlike best-effort UI listings, invalid policy entries must fail closed.
    pub fn kv_prefix(&self, prefix: &str) -> Result<Vec<(String, Value)>, StoreError> {
        query_prefix_pairs(self.0.tx, "kv", "key", "value_json", prefix, None)?.into_iter()
            .map(|(key, raw)| Ok((key, serde_json::from_str(&raw)?))).collect()
    }

    pub fn unanswered_chat_message(&self, scope: &str) -> Result<Option<(Value, Option<Value>)>, StoreError> {
        self.0.unanswered_chat_message(scope)
    }

    /// Use the store's timestamp for precedence, never a client-provided clock.
    pub fn get_kv_with_timestamp(&self, key: &str) -> Result<Option<(Value, i64)>, StoreError> {
        let row = query_one_opt(
            self.0.tx, "SELECT value_json, updated_at_ms FROM kv WHERE key = ?1", [key],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )?;
        row.map(|(raw, at)| Ok((serde_json::from_str(&raw)?, at))).transpose()
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>, StoreError> {
        self.0.get_session(id)
    }

    pub fn conversation_deleted(&self, id: &str) -> Result<bool, StoreError> {
        self.0.conversation_deleted(id)
    }

    /// Resolve ordinary native UUID spellings using a single primary-key query.
    /// Preserve exact, lower, upper precedence for tied timestamps and Bot bindings.
    pub fn session_candidates(&self, id: &str) -> Result<Vec<Session>, StoreError> {
        if !nola_types::is_session_uuid(id) {
            return Ok(self.get_session(id)?.into_iter().collect());
        }
        let lower = id.to_ascii_lowercase();
        let upper = id.to_ascii_uppercase();
        let mut rows = query_vec(self.0.tx,
            &format!("SELECT {SESSION_COLS} FROM sessions WHERE id IN (?1, ?2, ?3)"),
            params![id, lower, upper], row_to_session)?;
        if rows.is_empty() {
            // A mixed-case spelling may already exist in a published v2 store.
            rows = query_vec(self.0.tx,
                &format!("SELECT {SESSION_COLS} FROM sessions WHERE id = ?1 COLLATE NOCASE"),
                [id], row_to_session)?;
        }
        if rows.len() > 1 {
            rows.sort_by_key(|row| (row.id != id, row.id != lower));
        }
        Ok(rows)
    }

    pub fn list_module_records<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>, StoreError> {
        list_module_records_conn(self.0.tx, kind)
    }

    /// The handoff picker and acquire must agree about root eligibility before
    /// applying LIMIT. Do not materialize conversation history, configuration,
    /// inline avatars or lease owners while paging through a paired computer.
    pub fn handoff_directory_page(
        &self, limit: usize, offset: usize,
    ) -> Result<Vec<HandoffDirectoryEntry>, StoreError> {
        let rows = query_vec(self.0.tx,
            &format!("SELECT page.*,
                json_object(
                    'botId', json_extract(m.value_json, '$.botId'),
                    'bot_id', json_extract(m.value_json, '$.bot_id'),
                    'botName', coalesce(json_extract(m.value_json, '$.botName'), json_extract(m.value_json, '$.bot_name')),
                    'titleSource', json_extract(m.value_json, '$.titleSource'),
                    'isPinned', json(CASE json_type(m.value_json, '$.isPinned') WHEN 'true' THEN 'true' ELSE 'false' END),
                    'isArchived', json(CASE coalesce(json_type(m.value_json, '$.isArchived'), json_type(m.value_json, '$.is_archived')) WHEN 'true' THEN 'true' ELSE 'false' END),
                    'archiveChangedAtMs', json_extract(m.value_json, '$.archiveChangedAtMs')),
                json_object(
                    'botId', json_extract(c.value_json, '$.botId'),
                    'bot_id', json_extract(c.value_json, '$.bot_id'),
                    'botName', coalesce(json_extract(c.value_json, '$.botName'), json_extract(c.value_json, '$.bot_name')),
                    'executionHostBinding', json(CASE WHEN json_type(c.value_json, '$.executionHostBinding') = 'object' THEN '{{}}' END)),
                (SELECT MAX(created_at_ms) FROM events
                 WHERE scope = page.id AND kind IN ('user_message', 'chat_user', 'messaging_inbound')),
                CASE WHEN json_type(h.value_json, '$.expires_at_ms') = 'integer' THEN json_extract(h.value_json, '$.expires_at_ms') END
                FROM (SELECT {SESSION_COLS} FROM sessions WHERE {SESSION_FILTER}
                      AND length(CAST(id AS BLOB)) BETWEEN 1 AND 256
                      AND id NOT IN ('.', '..') AND instr(id, '/') = 0 AND instr(id, char(92)) = 0
                      AND instr(id, char(0)) = 0 AND id NOT GLOB ('*[' || char(1) || '-' || char(31) || char(127) || '-' || char(159) || ']*')
                      ORDER BY updated_at_ms DESC, id LIMIT ?1 OFFSET ?5) page
                LEFT JOIN kv m ON m.key = 'conv_meta:' || page.id
                LEFT JOIN kv c ON c.key = 'conv_settings:' || page.id
                LEFT JOIN kv h ON h.key = ?6 || page.id
                ORDER BY page.updated_at_ms DESC, page.id"),
            params![limit as i64, true, true, false, offset as i64, crate::conversation_access::HANDOFF_PREFIX],
            |row| Ok((row_to_session(row)?, row.get::<_, String>(7)?, row.get::<_, String>(8)?,
                      row.get::<_, Option<i64>>(9)?, row.get::<_, Option<i64>>(10)?)),
        )?;
        rows.into_iter().map(|(session, meta, settings, last_user_message_at_ms, expires_at_ms)| {
            Ok(HandoffDirectoryEntry {
                session, meta: serde_json::from_str(&meta)?, settings: serde_json::from_str(&settings)?,
                last_user_message_at_ms, expires_at_ms,
            })
        }).collect()
    }

    pub fn first_user_value<T>(
        &self, scope: &str, project: impl FnMut(i64, &Value) -> Option<T>,
    ) -> Result<Option<T>, StoreError> {
        self.0.first_user_value(scope, project)
    }

    /// Read-only Bot metadata. Strip inline images before crossing the SQLite
    /// boundary. This projection must never be used to write a Bot back.
    pub fn bot_without_avatar<T: DeserializeOwned>(&self, id: &str) -> Result<Option<T>, StoreError> {
        query_json_opt(self.0.tx,
            "SELECT json_remove(json, '$.avatar_image') FROM module_records WHERE kind='bot' AND id=?1",
            [id])
    }

    /// Stream newest first using the module index. A full directory can stop
    /// at the first omitted eligible record without decoding the remaining Bots.
    pub fn visit_bots_without_avatars<T: DeserializeOwned>(
        &self, mut visit: impl FnMut(&str, T) -> bool,
    ) -> Result<(), StoreError> {
        let mut stmt = self.0.tx.prepare_cached(
            "SELECT id, json_remove(json, '$.avatar_image') FROM module_records
             WHERE kind='bot' ORDER BY updated_at_ms DESC, id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let (id, raw) = row_to_string_pair(row)?;
            let record = match serde_json::from_str(&raw) {
                Ok(record) => record,
                Err(error) => {
                    eprintln!("nola-store: skipping incompatible Bot record id='{id}': {error}");
                    continue;
                }
            };
            if !visit(&id, record) { break; }
        }
        Ok(())
    }

    pub fn list_module_records_matching<T: DeserializeOwned>(
        &self, kind: &str, path: &str, owners: &[&str],
    ) -> Result<Vec<T>, StoreError> {
        self.0.list_module_records_matching(kind, path, owners)
    }

    /// Resolve verification history using the same ownership rules as the
    /// directory. An empty selection must never expand to every conversation.
    pub fn conversation_records<T: DeserializeOwned>(
        &self, kind: &str, owners: &[&str],
    ) -> Result<Vec<T>, StoreError> {
        self.session_records(kind, "$.conversation_id", owners)
    }

    /// Match a session identity field with UUID aliasing only. Use
    /// list_module_records_matching for run ids and other exact identifiers.
    pub fn session_records<T: DeserializeOwned>(
        &self, kind: &str, path: &str, owners: &[&str],
    ) -> Result<Vec<T>, StoreError> {
        let (native, exact): (Vec<_>, Vec<_>) = owners.iter().copied()
            .partition(|id| nola_types::is_session_uuid(id));
        let mut records = self.list_module_records_matching(kind, path, &exact)?;
        if !native.is_empty() {
            let rows = query_vec(self.0.tx,
                "SELECT id, json FROM module_records WHERE kind = ?1
                 AND CASE WHEN json_valid(json) THEN json_extract(json, ?3) END
                     COLLATE NOCASE IN (SELECT value FROM json_each(?2))
                 ORDER BY updated_at_ms DESC, id ASC",
                params![kind, serde_json::to_string(&native)?, path], row_to_string_pair,
            )?;
            records.extend(decode_module_records::<T>(kind, rows));
        }
        Ok(records)
    }

    /// Device goals require a foreground model callback, never the default
    /// Host route. Read only their IDs, without loading every goal's history.
    pub fn device_goal_ids(&self) -> Result<std::collections::HashSet<String>, StoreError> {
        let rows = query_vec(self.0.tx,
            "SELECT json_extract(value_json, '$.id') FROM kv WHERE key GLOB 'conv_goal:*'
               AND CASE WHEN json_valid(value_json) THEN json_extract(value_json, '$.execution_driver') END = 'device'
               AND json_type(value_json, '$.id') = 'text'",
            [], |r| r.get::<_, String>(0))?;
        Ok(rows.into_iter().collect())
    }

    /// Resolve a conversation binding from the durable goal, including
    /// older v2 records. Ambiguous ownership must never select a worker.
    pub fn goal_binding(&self, id: &str) -> Result<Option<(String, Value)>, StoreError> {
        let mut rows = query_vec(
            self.0.tx,
            "SELECT substr(key, 11), value_json FROM kv WHERE key GLOB 'conv_goal:*'
                AND CASE WHEN json_valid(value_json) THEN json_extract(value_json, '$.id') END = ?1 LIMIT 2",
            [id], row_to_string_pair,
        )?;
        let Some((owner, raw)) = rows.pop() else { return Ok(None) };
        let binding: Value = serde_json::from_str(&raw)?;
        if !rows.is_empty() || !self.goal_belongs_to(&owner, id, &binding)? {
            return Err(StoreError::Other("goal_ownership_mismatch".into()));
        }
        Ok(Some((owner, binding)))
    }

    /// An earlier v2 binding might not have an ownership marker. Do not
    /// expose its goal if another conversation also points to that record.
    pub fn goal_belongs_to(&self, owner: &str, id: &str, binding: &Value) -> Result<bool, StoreError> {
        let Some(bound) = binding["conversation_id"].as_str().or_else(|| binding["conversationId"].as_str())
        else { return Ok(false); };
        if !nola_types::same_session_id(bound, owner) || binding["id"] != id { return Ok(false); }
        if binding["owns_record"] == true { return Ok(true); }
        let other = query_one_opt(
            self.0.tx,
            "SELECT 1 FROM kv WHERE key GLOB 'conv_goal:*' AND key != ?1
                AND CASE WHEN json_valid(value_json) THEN json_extract(value_json, '$.id') END = ?2 LIMIT 1",
            params![format!("conv_goal:{owner}"), id], |_| Ok(()),
        )?;
        Ok(other.is_none())
    }

    /// Task rows may describe a child session as well as its owning
    /// conversation. Resolve the explicit owner before considering the child.
    /// Keep opaque identifiers byte-exact and only fold native UUID spelling.
    pub fn task_records(
        &self, kinds: &[&str], owners: &[&str],
    ) -> Result<Vec<(Value, i64)>, StoreError> {
        let (native, exact): (Vec<_>, Vec<_>) = owners.iter().copied().filter(|id| !id.is_empty())
            .partition(|id| nola_types::is_session_uuid(id));
        if kinds.is_empty() || (native.is_empty() && exact.is_empty()) { return Ok(Vec::new()); }
        let rows = query_vec(self.0.tx,
            "WITH tasks AS (
                SELECT kind, id, json, updated_at_ms,
                    CASE WHEN json_valid(json) THEN COALESCE(
                        NULLIF(json_extract(json, '$.owner_session_id'), ''),
                        NULLIF(json_extract(json, '$.parent_session_id'), ''),
                        NULLIF(json_extract(json, '$.parent_conversation_id'), ''),
                        NULLIF(json_extract(json, '$.conversation_id'), ''),
                        json_extract(json, '$.session_id')
                    ) END AS owner
                FROM module_records WHERE kind IN (SELECT value FROM json_each(?1))
             )
             SELECT json, updated_at_ms FROM tasks
             WHERE owner IN (SELECT value FROM json_each(?2))
                OR owner COLLATE NOCASE IN (SELECT value FROM json_each(?3))
             ORDER BY updated_at_ms DESC, id ASC, kind ASC",
            params![serde_json::to_string(kinds)?, serde_json::to_string(&exact)?, serde_json::to_string(&native)?],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )?;
        rows.into_iter().map(|(raw, at)| Ok((serde_json::from_str(&raw)?, at))).collect()
    }

    /// Lease heartbeats need only the current status and deadline, not the
    /// objective, accumulated progress notes or acceptance criteria.
    pub fn goal_lease_matches(&self, id: &str, deadline: i64) -> Result<bool, StoreError> {
        Ok(query_one_opt(
            self.0.tx,
            "SELECT 1 FROM module_records WHERE kind = 'goal' AND id = ?1
             AND json_extract(json, '$.status') = 'running'
             AND json_extract(json, '$.lease_until_ms') = ?2",
            params![id, deadline], |_| Ok(()),
        )?.is_some())
    }

    pub fn get_module_record<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>, StoreError> {
        self.0.get_module_record(kind, id)
    }

    pub fn latest_event_sequence(&self, scope: &str) -> Result<i64, StoreError> {
        self.0.latest_event_sequence(scope)
    }
}

/// Paired journals contain copies of the conversation outside the message table. Use their
/// stored identities to identify runs, since conversation IDs may themselves contain colons.
fn delete_paired_journals(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<(), StoreError> {
    let mut runs = std::collections::BTreeSet::<String>::new();
    let mut request_digests = std::collections::BTreeSet::<String>::new();
    const ID_CONV: &str = "$.identity.conversation_id";
    const ID_RUN: &str = "$.identity.run_id";
    const ID_SUB: &str = "$.identity.submission_id";
    for (namespace, scoped, owner_path, run_path) in [
        ("remote_sub_server_receipt", true, ID_CONV, ID_SUB),
        ("remote_sub_receipt", true, ID_CONV, ID_SUB),
        ("observed_remote_run", true, ID_CONV, ID_SUB),
        ("remote_sub_intent", false, ID_CONV, ID_SUB),
        ("source_submission", false, ID_CONV, ID_SUB),
        ("journal_head", true, ID_CONV, ID_RUN),
        ("run_admission_head", true, ID_CONV, ID_RUN),
        ("run_admissions", true, "$[0].identity.conversation_id", "$[0].identity.run_id"),
        ("run_terminal_seal", true, ID_CONV, ID_RUN),
        ("received_admission", false, ID_CONV, ID_RUN),
        ("terminal_reception", false, "$.seal.identity.conversation_id", "$.seal.identity.run_id"),
        ("received_journal", false, ID_CONV, ID_RUN),
        ("remote_context_usage", false, ID_CONV, ID_RUN),
        ("committed_run", false, "$.conversation_id", "$.run_id"),
        ("run_terminal", false, "$.conversation_id", "$.run_id"),
        ("run_identity", false, "$.conversation_id", "$.run_id"),
        ("prepared_in_place_resend_op", false, "$.conversation_id", "$.run_id"),
        ("prepared_in_place_resend_op", false, "$.input.conversation_id", "$.run_id"),
    ] {
        let scope = if scoped { format!("{namespace}:{id}") } else { namespace.to_owned() };
        let records = query_vec(
            tx,
            "SELECT key, json_extract(value_json,?4), json_extract(value_json,'$.identity.client_id'),
                    json_extract(value_json,'$.request_digest') FROM kv
             WHERE key >= ?1 AND key < ?2 AND json_extract(value_json,?3)=?5",
            params![format!("{scope}:"), format!("{scope};"), owner_path, run_path, id],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?, r.get::<_, Option<String>>(3)?)),
        )?;
        for (key, run, client, digest) in records {
            tx.execute("DELETE FROM kv WHERE key=?1", [&key])?;
            if let Some(run) = run {
                if matches!(namespace, "remote_sub_intent" | "remote_sub_receipt") {
                    tx.execute("DELETE FROM kv WHERE key=?1 AND COALESCE(json_extract(value_json,'$.conversation_id'),
                        json_extract(value_json,'$.conversationId'),?2)=?2", params![format!("remote_sub_req:{id}:{run}"), id])?;
                    if let Some(digest) = &digest {
                        tx.execute("DELETE FROM kv WHERE key=?1", [format!("remote_sub_req_digest:{id}:{digest}")])?;
                    }
                }
                runs.insert(run);
            }
            if let Some(client) = client {
                tx.execute("DELETE FROM kv WHERE key=?1", [format!("paired_latest:{id}:{client}")])?;
            }
            if let Some(suffix) = key.strip_prefix("terminal_reception:") {
                tx.execute("DELETE FROM kv WHERE key=?1",[format!("terminal_manifest_staged:{suffix}")])?;
            }
            if namespace == "source_submission" {
                if let Some(digest) = digest { request_digests.insert(digest); }
            }
        }
    }
    for (ns, path) in [("received_run_owner", "$[1].conversation_id"), ("received_message_owner", "$.conversation_id"),
        ("received_journal_owner", ID_CONV)]
    {
        tx.execute("DELETE FROM kv WHERE key>=?1 AND key<?2 AND json_extract(value_json,?3)=?4",
            params![format!("{ns}:{id}:"), format!("{ns}:{id};"), path, id])?;
    }
    // Staged content carries its owner in the JSON suffix, not in the text body.
    tx.execute(
        "DELETE FROM kv WHERE key>=?1 AND key<?2 AND CASE WHEN json_valid(substr(key,length(?1)+1))
            THEN json_extract(substr(key,length(?1)+1),'$[1].conversation_id')=?3 ELSE 0 END",
        params![format!("journal_stage:{id}:"), format!("journal_stage:{id};"), id],
    )?;
    // Abandoning an unacknowledged request can leave a frozen copy without a receipt.
    for ns in ["remote_sub_req", "remote_sub_req_digest"] {
        tx.execute("DELETE FROM kv WHERE key>=?1 AND key<?2 AND COALESCE(json_extract(value_json,'$.conversation_id'),
            json_extract(value_json,'$.conversationId'))=?3", params![format!("{ns}:{id}:"), format!("{ns}:{id};"), id])?;
    }
    StoreTx { tx }.forget_conversation_source(id)?;
    for run in runs {
        for ns in ["source_submission_by_run", "journal_records", "run_terminal_manifest"] {
            tx.execute("DELETE FROM kv WHERE key=?1", [format!("{ns}:{id}:{run}")])?;
        }
        for ns in ["assistant_journal_content", "assistant_journal_content_by_root"] {
            let k = format!("{ns}:{id}:{run}");
            tx.execute("DELETE FROM kv WHERE key>=?1 AND key<?2", params![format!("{k}:"), format!("{k};")])?;
        }
    }
    tx.execute(
        "DELETE FROM module_records WHERE kind IN ('assistant_journal_part','assistant_journal_record')
         AND COALESCE(json_extract(json,'$.identity.conversation_id'),json_extract(json,'$.header.identity.conversation_id'))=?1",
        [id],
    )?;
    for ns in ["journal_heads_by_conv", "paired_worker", "active_run", "remote_sub_intent"] {
        tx.execute("DELETE FROM kv WHERE key=?1", [format!("{ns}:{id}")])?;
    }
    for digest in request_digests {
        tx.execute(
            "DELETE FROM kv WHERE key=?1 AND NOT EXISTS (SELECT 1 FROM kv WHERE key >= 'source_submission:'
             AND key < 'source_submission;' AND json_extract(value_json,'$.request_digest')=?2)",
            params![format!("source_submission_req:{digest}"), digest],
        )?;
    }
    Ok(())
}

const SESSION_COLS: &str = "id, title, workspace_root, model_connection, model_id, created_at_ms, updated_at_ms";
const EVENT_COLS: &str = "scope, seq, kind, payload_json, created_at_ms";
const MEMORY_COLS: &str = "id, namespace, title, content, tags_json, created_at_ms, updated_at_ms";
const MEMORY_M_COLS: &str = "m.id, m.namespace, m.title, m.content, m.tags_json, m.created_at_ms, m.updated_at_ms";
const SYMBOL_COLS: &str = "id, workspace_root, rel_path, name, qualified_name, kind, language, start_line, end_line, signature";
const SYMBOL_S_COLS: &str = "s.id, s.workspace_root, s.rel_path, s.name, s.qualified_name, s.kind, s.language, s.start_line, s.end_line, s.signature";
// ?2 restricts to roots, ?3 excludes namespaced ids, ?4 includes automation.
const SESSION_FILTER: &str = "(NOT ?3 OR instr(sessions.id, ':') = 0 OR (?4 AND sessions.id LIKE 'automation:%')) AND (?4 OR (
    sessions.id NOT LIKE 'automation:%'
    AND sessions.id NOT LIKE 'auto-%'
    AND sessions.id NOT LIKE 'auto\\_%' ESCAPE '\\'
    AND NOT EXISTS (SELECT 1 FROM kv WHERE key = 'conv_meta:' || sessions.id AND json_extract(value_json, '$.origin') = 'automation' COLLATE NOCASE)
)) AND (NOT ?2 OR (
    sessions.id NOT LIKE 'goal\\_%' ESCAPE '\\'
    AND sessions.id NOT LIKE 'orch\\_work\\_%' ESCAPE '\\'
    AND NOT EXISTS (SELECT 1 FROM kv WHERE key = 'conversation_access_parent:' || sessions.id)
    AND NOT EXISTS (SELECT 1 FROM kv WHERE key = 'conv_meta:' || sessions.id AND length(json_extract(value_json, '$.fanoutParentId')) > 0)
    AND NOT EXISTS (
        SELECT 1 FROM kv
        WHERE key = 'conv_settings:' || sessions.id
          AND (
              json_type(value_json, '$.agentRoomOwner') = 'object'
              OR (json_type(value_json) = 'text' AND json_type(json_extract(value_json, '$'), '$.agentRoomOwner') = 'object')
          )
    )
    AND NOT EXISTS (
        SELECT 1 FROM module_records
        WHERE kind='durable_task' AND id=substr(sessions.id,5)
          AND json_extract(json,'$.session_id')=sessions.id
          AND length(json_extract(json,'$.parent_session_id'))>0
    )
))";

/// Read projection only. Bot metadata contains display fields, never credentials.
pub struct HandoffDirectoryEntry {
    pub session: Session,
    pub meta: Value,
    pub settings: Value,
    pub last_user_message_at_ms: Option<i64>,
    pub expires_at_ms: Option<i64>,
}

pub struct ConversationDirectoryEntry {
    pub session: Session,
    pub meta: Value,
    pub settings: Option<Value>,
    pub knowledge: Option<Value>,
    pub last_user_message_at_ms: Option<i64>,
}

/// Returns the smallest valid UTF-8 string strictly greater than every string starting with
/// `prefix` (in SQLite `BINARY` / UTF-8 byte order), or `None` when `prefix` is empty or
/// consists solely of `char::MAX` (`\u{10FFFF}`).
fn next_prefix_upper_bound(prefix: &str) -> Option<String> {
    for (byte_idx, ch) in prefix.char_indices().rev() {
        let next = match ch {
            '\u{D7FF}' => Some('\u{E000}'),
            c if c < char::MAX => char::from_u32(c as u32 + 1),
            _ => None,
        };
        if let Some(next_ch) = next {
            let mut upper = String::with_capacity(byte_idx + next_ch.len_utf8());
            upper.push_str(&prefix[..byte_idx]);
            upper.push(next_ch);
            return Some(upper);
        }
    }
    None
}

pub(crate) fn ensure_parent_dir(path: &Path) -> Result<(), StoreError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    Ok(())
}

fn temp_sibling_path(base: &Path, tag: &str) -> Result<std::path::PathBuf, StoreError> {
    let mut nonce = [0u8; 8];
    getrandom::getrandom(&mut nonce).map_err(|e| StoreError::Other(format!("csprng failed: {e}")))?;
    let hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    Ok(std::path::PathBuf::from(format!("{}.{tag}.{hex}", base.display())))
}

fn read_pragma_u32(conn: &Connection, pragma: &str) -> Result<u32, StoreError> {
    Ok(conn.query_row(pragma, [], |r| Ok(r.get::<_, i64>(0)? as u32))?)
}

fn query_vec<T>(
    conn: &Connection, sql: &str, params: impl rusqlite::Params,
    map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, StoreError> {
    Ok(conn.prepare_cached(sql)?.query_map(params, map)?.collect::<Result<Vec<_>, _>>()?)
}

fn query_one_opt<T>(
    conn: &Connection, sql: &str, params: impl rusqlite::Params,
    map: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Option<T>, StoreError> {
    Ok(conn.prepare_cached(sql)?.query_row(params, map).optional()?)
}

pub(crate) fn query_json_opt<T: DeserializeOwned>(
    conn: &Connection, sql: &str, params: impl rusqlite::Params,
) -> Result<Option<T>, StoreError> {
    let raw: Option<String> = query_one_opt(conn, sql, params, |r| r.get(0))?;
    Ok(raw.as_deref().map(serde_json::from_str).transpose()?)
}

pub(crate) fn upsert_kv_raw(conn: &Connection, key: &str, raw: &str, ts: i64) -> Result<(), StoreError> {
    conn.prepare_cached(
        "INSERT INTO kv (key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
    )?.execute(params![key, raw, ts])?;
    Ok(())
}

fn upsert_kv_conn(conn: &Connection, key: &str, value: &Value) -> Result<(), StoreError> {
    upsert_kv_raw(conn, key, &serde_json::to_string(value)?, now_ms())
}

fn upsert_module_record_conn<T: Serialize>(conn: &Connection, kind: &str, id: &str, record: &T) -> Result<(), StoreError> {
    let raw = serde_json::to_string(record)?;
    conn.prepare_cached(
        "INSERT INTO module_records (kind, id, json, updated_at_ms) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(kind, id) DO UPDATE SET json = excluded.json, updated_at_ms = excluded.updated_at_ms",
    )?.execute(params![kind, id, raw, now_ms()])?;
    Ok(())
}

fn exec_affected(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<bool, StoreError> {
    Ok(conn.prepare_cached(sql)?.execute(params)? > 0)
}

fn row_to_string_pair(r: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String)> {
    Ok((r.get(0)?, r.get(1)?))
}

fn query_prefix_pairs(
    conn: &Connection, table: &str, key_col: &str, val_col: &str, prefix: &str, extra_eq: Option<(&str, &str)>,
) -> Result<Vec<(String, String)>, StoreError> {
    let (mut vals, mut conds) = (Vec::with_capacity(3), Vec::with_capacity(3));
    if let Some((col, val)) = extra_eq {
        vals.push(rusqlite::types::Value::Text(val.to_string()));
        conds.push(format!("{col} = ?{}", vals.len()));
    }
    vals.push(rusqlite::types::Value::Text(prefix.to_string()));
    conds.push(format!("{key_col} >= ?{}", vals.len()));
    if let Some(upper) = next_prefix_upper_bound(prefix) {
        vals.push(rusqlite::types::Value::Text(upper));
        conds.push(format!("{key_col} < ?{}", vals.len()));
    }
    let sql = format!("SELECT {key_col}, {val_col} FROM {table} WHERE {} ORDER BY {key_col} ASC", conds.join(" AND "));
    query_vec(conn, &sql, params_from_iter(vals), row_to_string_pair)
}

fn delete_source_chunks_tx(tx: &rusqlite::Transaction<'_>, source_id: &str) -> Result<usize, StoreError> {
    let deleted = tx.execute("DELETE FROM doc_chunks WHERE source_id = ?1", params![source_id])?;
    tx.execute("DELETE FROM doc_chunks_fts WHERE source_id = ?1", params![source_id])?;
    tx.execute("DELETE FROM doc_files WHERE source_id = ?1", params![source_id])?;
    Ok(deleted)
}

fn delete_source_paths_tx(tx: &rusqlite::Transaction<'_>, source_id: &str, paths: &[&str]) -> Result<(), StoreError> {
    let paths = serde_json::to_string(paths)?;
    // One scan of the text index for all of them, and none when the index has nothing of them yet.
    if tx.execute("DELETE FROM doc_files WHERE source_id = ?1 AND path IN (SELECT value FROM json_each(?2))", params![source_id, paths])? == 0 {
        return Ok(());
    }
    tx.execute(
        "DELETE FROM doc_chunks_fts WHERE id IN (SELECT id FROM doc_chunks WHERE source_id = ?1 AND path IN (SELECT value FROM json_each(?2)))",
        params![source_id, paths],
    )?;
    tx.execute("DELETE FROM doc_chunks WHERE source_id = ?1 AND path IN (SELECT value FROM json_each(?2))", params![source_id, paths])?;
    Ok(())
}

pub(crate) fn conversation_deleted_in(
    get: &dyn Fn(&str) -> Result<Option<Value>, StoreError>, id: &str,
) -> Result<bool, StoreError> {
    let marked = |owner: &str| get(&format!("conversation_tombstone:{owner}")).map(|v| v.is_some());
    if marked(id)? { return Ok(true); }
    // Native deletion writes both standard spellings, so only a mixed-case
    // caller needs a second lookup. Preserve case in every other namespace.
    if nola_types::is_session_uuid(id)
        && id.bytes().any(|b| b.is_ascii_uppercase())
        && id.bytes().any(|b| b.is_ascii_lowercase())
    {
        return marked(&id.to_ascii_lowercase());
    }
    Ok(false)
}

fn get_session_conn(conn: &Connection, id: &str) -> Result<Option<Session>, StoreError> {
    query_one_opt(conn, &format!("SELECT {SESSION_COLS} FROM sessions WHERE id = ?1"), params![id], row_to_session)
}

fn upsert_memory_embedding_conn(
    conn: &Connection, memory_id: &str, model: &str, vector: &[f32], ts: i64,
) -> Result<(), StoreError> {
    conn.prepare_cached(
        "INSERT INTO memory_embeddings (memory_id, model, dims, vector_blob, updated_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(memory_id) DO UPDATE SET model = excluded.model, dims = excluded.dims, vector_blob = excluded.vector_blob, updated_at_ms = excluded.updated_at_ms",
    )?.execute(params![memory_id, model, vector.len() as i64, encode_f32_vec_le(vector), ts])?;
    Ok(())
}

fn row_to_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?, title: r.get(1)?, workspace_root: r.get(2)?,
        model_connection: r.get(3)?, model_id: r.get(4)?,
        created_at_ms: r.get(5)?, updated_at_ms: r.get(6)?,
    })
}

fn decode_event(row: &rusqlite::Row<'_>) -> Result<StoredEvent, StoreError> {
    Ok(StoredEvent {
        scope: row.get(0)?, seq: row.get(1)?, kind: row.get(2)?,
        payload: serde_json::from_str(&row.get::<_, String>(3)?)?,
        created_at_ms: row.get(4)?,
    })
}

fn query_events(conn: &Connection, sql: &str, params: impl rusqlite::Params) -> Result<Vec<StoredEvent>, StoreError> {
    // Decode each row before advancing SQLite. Do not retain a second copy
    // of every document payload alongside the parsed events.
    let mut stmt = conn.prepare_cached(sql)?;
    let mut rows = stmt.query(params)?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(decode_event(row)?);
    }
    Ok(out)
}

/// Editor and dashboard reads must observe indexed text and lifecycle together.
pub type MemoryRow = (MemoryItem, Option<nola_types::memory::MemoryMetadata>);

fn read_memory_rows(conn: &Connection, id: Option<&str>, limit: usize) -> Result<Vec<MemoryRow>, StoreError> {
    let filter = if id.is_some() { "WHERE m.id = ?3" } else { "" };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT {MEMORY_M_COLS}, r.json FROM memory_items m
         LEFT JOIN module_records r ON r.kind = ?1 AND r.id = m.id
         {filter} ORDER BY m.updated_at_ms DESC, m.id LIMIT ?2"
    ))?;
    let limit = limit.clamp(1, i64::MAX as usize) as i64;
    let kind = nola_types::memory::KIND_MEMORY_META;
    let mut rows = match id {
        Some(id) => stmt.query(params![kind, limit, id])?,
        None => stmt.query(params![kind, limit])?,
    };
    let mut result = Vec::new();
    while let Some(row) = rows.next()? {
        let raw: Option<String> = row.get(7)?;
        result.push((row_to_memory_item(row)?, raw.as_deref().map(serde_json::from_str).transpose()?));
    }
    Ok(result)
}

fn row_to_memory_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryItem> {
    let tags_raw: String = r.get(4)?;
    Ok(MemoryItem {
        id: r.get(0)?, namespace: r.get(1)?, title: r.get(2)?, content: r.get(3)?,
        tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
        created_at_ms: r.get(5)?, updated_at_ms: r.get(6)?,
    })
}

fn row_to_sync_change(r: &rusqlite::Row<'_>) -> rusqlite::Result<SyncChangeRecord> {
    Ok(SyncChangeRecord {
        id: r.get(0)?, scope: r.get(1)?, entity_kind: r.get(2)?, entity_id: r.get(3)?,
        payload_json: r.get(4)?, created_at_ms: r.get(5)?, resolved: r.get::<_, i64>(6)? != 0,
    })
}

fn row_to_doc_chunk_hit(r: &rusqlite::Row<'_>, with_score: bool) -> rusqlite::Result<DocChunkHit> {
    Ok(DocChunkHit {
        id: r.get(0)?, source_id: r.get(1)?, path: r.get(2)?, chunk_index: r.get(3)?,
        content: r.get(4)?, sha256: r.get(5)?, updated_at_ms: r.get(6)?,
        score: if with_score { r.get(7)? } else { 0.0 },
    })
}

fn row_to_code_symbol(r: &rusqlite::Row<'_>) -> rusqlite::Result<CodeSymbolRow> {
    Ok(CodeSymbolRow {
        id: r.get(0)?, workspace_root: r.get(1)?, rel_path: r.get(2)?, name: r.get(3)?,
        qualified_name: r.get(4)?, kind: r.get(5)?, language: r.get(6)?,
        start_line: r.get(7)?, end_line: r.get(8)?, signature: r.get(9)?,
    })
}

fn row_to_code_edge(r: &rusqlite::Row<'_>) -> rusqlite::Result<CodeEdgeRow> {
    Ok(CodeEdgeRow {
        workspace_root: r.get(0)?, from_symbol: r.get(1)?, to_symbol: r.get(2)?,
        rel_path: r.get(3)?, line: r.get(4)?, edge_kind: r.get(5)?,
    })
}

/// Things people set up and later look for in the same place. They are listed newest
/// first, and changing one does not move it. Upserts keep the row, so its rowid is
/// the order of creation.
const KINDS_THAT_KEEP_THEIR_PLACE: [&str; 8] =
    ["automation", "bot", "data_source", "expert_peer", "messaging_channel", "model", "plugin", "skill"];

fn list_module_records_conn<T: DeserializeOwned>(conn: &Connection, kind: &str) -> Result<Vec<T>, StoreError> {
    let sql = if KINDS_THAT_KEEP_THEIR_PLACE.contains(&kind) {
        "SELECT id, json FROM module_records WHERE kind = ?1 ORDER BY rowid DESC"
    } else {
        "SELECT id, json FROM module_records WHERE kind = ?1 ORDER BY updated_at_ms DESC, id ASC"
    };
    let rows = query_vec(conn, sql, params![kind], row_to_string_pair)?;
    Ok(decode_module_records(kind, rows))
}

fn list_module_records_matching_conn<T: DeserializeOwned>(
    conn: &Connection, kind: &str, path: &str, owners: &[&str],
) -> Result<Vec<T>, StoreError> {
    if owners.is_empty() { return Ok(Vec::new()); }
    let rows = query_vec(conn,
        "SELECT id, json FROM module_records WHERE kind = ?1
         AND CASE WHEN json_valid(json) THEN json_extract(json, ?2) END IN (SELECT value FROM json_each(?3))
         ORDER BY updated_at_ms DESC, id ASC",
        params![kind, path, serde_json::to_string(owners)?], row_to_string_pair,
    )?;
    Ok(decode_module_records(kind, rows))
}

fn decode_module_records<T: DeserializeOwned>(kind: &str, rows: Vec<(String, String)>) -> Vec<T> {
    rows.into_iter().filter_map(|(id, raw)| match serde_json::from_str::<T>(&raw) {
        Ok(rec) => Some(rec),
        Err(e) => {
            eprintln!("nola-store: skipping incompatible module_record kind='{kind}' id='{id}': {e}");
            None
        }
    }).collect()
}

fn latest_event_sequence_conn(conn: &Connection, scope: &str) -> Result<i64, StoreError> {
    Ok(query_one_opt(conn, "SELECT max_seq FROM event_watermarks WHERE scope=?1", [scope], |r| r.get(0))?.unwrap_or(0))
}

fn insert_event_with_watermark_tx(
    tx: &rusqlite::Transaction<'_>, scope: &str, kind: &str, payload_json: &str,
    searchable_text: Option<&str>, ts: i64, cap: i64, prune_fts: bool,
) -> Result<i64, StoreError> {
    let next_seq = latest_event_sequence_conn(tx, scope)? + 1;
    tx.prepare_cached("INSERT INTO events (scope, seq, kind, payload_json, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5)")?
        .execute(params![scope, next_seq, kind, payload_json, ts])?;
    if let Some(text) = searchable_text.filter(|t| !t.is_empty()) {
        tx.prepare_cached("INSERT INTO events_fts (scope_id, seq, kind, text) VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![scope, next_seq, kind, with_cjk_pairs(text)])?;
    }
    // Per-scope pruning: NEVER evicts events belonging to any other scope!
    let cutoff_seq = next_seq.saturating_sub(cap);
    if cutoff_seq > 0 {
        tx.prepare_cached("DELETE FROM events WHERE scope = ?1 AND seq <= ?2")?.execute(params![scope, cutoff_seq])?;
        if prune_fts {
            tx.prepare_cached("DELETE FROM events_fts WHERE scope_id = ?1 AND CAST(seq AS INTEGER) <= ?2")?
                .execute(params![scope, cutoff_seq])?;
        }
    }
    tx.prepare_cached(
        "INSERT INTO event_watermarks (scope, min_retained_seq, max_seq) VALUES (?1, ?2, ?3)
         ON CONFLICT(scope) DO UPDATE SET
           min_retained_seq = MAX(event_watermarks.min_retained_seq, excluded.min_retained_seq),
           max_seq = excluded.max_seq",
    )?.execute(params![scope, (cutoff_seq + 1).max(1), next_seq])?;
    Ok(next_seq)
}

fn delete_code_file_index_rows_tx(tx: &rusqlite::Transaction<'_>, workspace_root: &str, rel_path: &str) -> Result<(), StoreError> {
    for sql in [
        "DELETE FROM code_symbols_fts WHERE id IN (SELECT id FROM code_symbols WHERE workspace_root = ?1 AND rel_path = ?2)",
        "DELETE FROM code_symbols WHERE workspace_root = ?1 AND rel_path = ?2",
        "DELETE FROM code_edges WHERE workspace_root = ?1 AND rel_path = ?2",
    ] {
        tx.execute(sql, params![workspace_root, rel_path])?;
    }
    Ok(())
}

/// Connection and editor-only fields share one row and one revision.
#[derive(Clone, Serialize, Deserialize)]
pub struct McpRecord {
    #[serde(flatten)]
    pub config: McpServerConfig,
    #[serde(default)]
    pub created_at_ms: i64,
    #[serde(default)]
    pub extras: serde_json::Map<String, Value>,
    #[serde(skip)]
    pub revision: i64,
}

/// What the last contact with a server showed. Gone as soon as the server is edited or removed.
pub fn mcp_status_key(id: &str) -> String { format!("mcp_status:{id}") }

impl McpRecord {
    pub fn new(config: McpServerConfig) -> Self {
        Self { config, created_at_ms: now_ms(), extras: Default::default(), revision: 0 }
    }
}

fn decode_mcp_row((raw, revision): (String, i64)) -> Result<McpRecord, StoreError> {
    let mut record: McpRecord = serde_json::from_str(&raw)?;
    record.revision = revision;
    // Older records kept the time limit among the unknown fields.
    for key in ["timeout_ms", "timeoutMs"] {
        if let Some(limit) = record.extras.remove(key) { record.config.timeout_ms = record.config.timeout_ms.or(limit.as_u64()); }
    }
    Ok(record)
}

fn read_mcp_rows(conn: &rusqlite::Connection) -> Result<Vec<McpRecord>, StoreError> {
    query_vec(
        conn,
        "SELECT json, updated_at_ms FROM mcp_servers ORDER BY id",
        [],
        |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
    )?
    .into_iter()
    .map(decode_mcp_row)
    .collect()
}

impl StoreTx<'_> {
    /// Read a consistent snapshot without opening a second connection or transaction.
    pub fn snapshot(&self) -> StoreSnapshot<'_> {
        StoreSnapshot(StoreTx { tx: self.tx })
    }

    /// Use exactly the directory visibility predicate, including hidden
    /// automation and child sessions, without scanning the directory.
    pub fn is_root_conversation(&self, id: &str) -> Result<bool, StoreError> {
        let mut stmt = self.tx.prepare_cached(&format!(
            "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=?1 AND {SESSION_FILTER})"
        ))?;
        Ok(stmt.query_row(params![id, true, true, false], |row| row.get(0))?)
    }

    pub(crate) fn bot_capabilities(&self, owner: &str) -> Result<Option<nola_types::conversation_access::BotCapabilities>, StoreError> {
        query_json_opt(self.tx, "
            SELECT COALESCE(json_extract(json, '$.capabilities'), '{}')
            FROM module_records
            WHERE kind = 'bot' AND id = (
                SELECT binding FROM (
                    SELECT key, COALESCE(
                        CASE WHEN json_type(value_json, '$.botId') = 'text' THEN NULLIF(trim(json_extract(value_json, '$.botId')), '') END,
                        CASE WHEN json_type(value_json, '$.bot_id') = 'text' THEN NULLIF(trim(json_extract(value_json, '$.bot_id')), '') END
                    ) AS binding FROM kv WHERE key IN (?1, ?2)
                ) WHERE binding IS NOT NULL ORDER BY key = ?1 DESC LIMIT 1
            )", params![format!("conv_meta:{owner}"), format!("conv_settings:{owner}")])
    }

    pub fn conversation_deleted(&self, id: &str) -> Result<bool, StoreError> {
        conversation_deleted_in(&|key| self.get_kv(key), id)
    }

    pub fn upsert_session(&self, session: &Session) -> Result<(), StoreError> {
        // Nobody could open such a conversation, and the clients refuse a list that has one.
        if session.id.trim().is_empty() { return Err(StoreError::Other("a conversation needs an id".into())); }
        let ts = now_ms();
        self.tx.execute(
            "INSERT INTO sessions (id, title, workspace_root, model_connection, model_id, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET title = excluded.title, workspace_root = excluded.workspace_root,
               model_connection = excluded.model_connection, model_id = excluded.model_id, updated_at_ms = excluded.updated_at_ms",
            params![session.id, session.title, session.workspace_root, session.model_connection, session.model_id, session.created_at_ms, session.updated_at_ms],
        )?;
        Store::bump_conversations_projection_tx(self.tx, "session_upserted", &session.id, ts)
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>, StoreError> {
        get_session_conn(self.tx, id)
    }

    /// An older binding may point to a pre-existing standalone goal, so detach it without removing that record.
    pub fn clear_conversation_goal(&self, conversation_id: &str) -> Result<(), StoreError> {
        let key = format!("conv_goal:{conversation_id}");
        if let Some(binding) = self.get_kv(&key)? {
            if binding["owns_record"] == true && binding["conversation_id"] == conversation_id {
                if let Some(id) = binding["id"].as_str() {
                    self.delete_module_record("goal", id)?;
                }
            }
        }
        self.delete_kv(&key)?;
        self.delete_kv(&format!("conv_goal_ops:{conversation_id}"))?;
        Ok(())
    }

    pub fn latest_event_sequence(&self, scope: &str) -> Result<i64, StoreError> {
        latest_event_sequence_conn(self.tx, scope)
    }

    /// Stop at the first usable user payload. Keep the read in the caller's write
    /// transaction so a concurrent rewind cannot change the owner of a title.
    pub fn first_user_value<T>(&self, scope: &str, mut project: impl FnMut(i64, &Value) -> Option<T>)
        -> Result<Option<T>, StoreError>
    {
        let mut stmt = self.tx.prepare_cached(
            "SELECT seq, payload_json FROM events WHERE scope = ?1
             AND kind IN ('user_message','chat_user') ORDER BY seq",
        )?;
        let mut rows = stmt.query([scope])?;
        while let Some(row) = rows.next()? {
            let payload = serde_json::from_str(&row.get::<_, String>(1)?)?;
            if let Some(value) = project(row.get(0)?, &payload) {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    /// Only recover into the original, still unanswered transcript tail.
    /// The last message of a chat when nothing answers it, with the model state
    /// that was saved after it.
    pub fn unanswered_chat_message(&self, scope: &str) -> Result<Option<(Value, Option<Value>)>, StoreError> {
        let message = query_one_opt(
            self.tx,
            "SELECT payload_json, created_at_ms FROM events WHERE scope = ?1
             AND seq = (SELECT MAX(seq) FROM events WHERE scope = ?1 AND kind = 'chat_user')
             AND NOT EXISTS (SELECT 1 FROM events later WHERE later.scope = ?1 AND later.seq > events.seq
                 AND later.kind IN ('user_message','assistant_message','chat_assistant','turn_completed','turn_failed',
                     'run_error','messaging_inbound','messaging_outbound'))",
            [scope], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )?;
        let Some((payload, at)) = message else { return Ok(None) };
        let state = query_json_opt(
            self.tx, "SELECT value_json FROM kv WHERE key = ?1 AND updated_at_ms >= ?2",
            params![format!("session_state:{scope}"), at],
        )?;
        Ok(Some((serde_json::from_str(&payload)?, state)))
    }

    pub fn is_unanswered_message(&self, scope: &str, seq: i64, id: &str) -> Result<bool, StoreError> {
        let message = query_json_opt(
            self.tx,
            "SELECT payload_json FROM events WHERE scope = ?1 AND seq = ?2 AND kind = 'user_message'
             AND NOT EXISTS (SELECT 1 FROM events WHERE scope = ?1 AND seq > ?2
                 AND kind IN ('user_message','chat_user','assistant_message','chat_assistant'))",
            params![scope, seq],
        )?;
        Ok(message.is_some_and(|v: Value| v["id"] == id))
    }

    pub fn append_event(
        &self, scope: &str, kind: &str, payload: Value, max_events_per_scope: i64,
    ) -> Result<SessionEvent, StoreError> {
        let payload_json = serde_json::to_string(&payload)?;
        let ts = now_ms();
        // High-frequency internal lifecycle events (tool_started/tool_finished/session_started)
        // never appear in sidebar titles/previews or transcript text search; skipping FTS5 indexing
        // and global conversation-list projection bumps eliminates write amplification during tool bursts.
        let is_internal_lifecycle = matches!(kind, "tool_started" | "tool_finished" | "session_started");
        let searchable_text = if is_internal_lifecycle { None } else { Some(extract_searchable_event_text(&payload)) };
        let seq = insert_event_with_watermark_tx(
            self.tx, scope, kind, &payload_json, searchable_text.as_deref(), ts, max_events_per_scope.max(1), !is_internal_lifecycle,
        )?;
        if !is_internal_lifecycle
            && self.tx.execute("UPDATE sessions SET updated_at_ms = ?1 WHERE id = ?2", params![ts, scope])? > 0
            && !scope.starts_with("__proj__:")
        {
            Store::bump_conversations_projection_tx(self.tx, "session_event", scope, ts)?;
        }
        Ok(SessionEvent { scope: scope.to_string(), seq, kind: kind.to_string(), payload, created_at_ms: ts })
    }

    /// A received assistant message and its journal cursor are committed in the
    /// same transaction. There is no need to reconstruct the full transcript.
    pub fn has_assistant_reply(&self, scope: &str, run: &str, assistant: &str) -> Result<bool, StoreError> {
        Ok(self.tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM events WHERE scope=?1 AND kind IN ('assistant_message','chat_assistant')
             AND (json_extract(payload_json, '$.run_id')=?2 OR json_extract(payload_json,'$.message_id')=?3
                  OR json_extract(payload_json,'$.id')=?3))",
            params![scope,run,assistant], |row| row.get(0),
        )?)
    }

    pub fn list_module_records_with_prefix<T: DeserializeOwned>(&self, kind: &str, id_prefix: &str) -> Result<Vec<T>, StoreError> {
        let rows = query_prefix_pairs(self.tx, "module_records", "id", "json", id_prefix, Some(("kind",kind)))?;
        // Unlike a best-effort list view, terminal materialization cannot skip a
        // malformed part and declare the whole turn complete.
        rows.into_iter().map(|(_, raw)| Ok(serde_json::from_str(&raw)?)).collect()
    }

    pub fn mcp_records(&self) -> Result<Vec<McpRecord>, StoreError> { read_mcp_rows(self.tx) }

    pub fn mcp_record(&self, id: &str) -> Result<Option<McpRecord>, StoreError> {
        query_one_opt(self.tx, "SELECT json, updated_at_ms FROM mcp_servers WHERE id=?1", [id], |r| Ok((r.get(0)?, r.get(1)?)))?
            .map(decode_mcp_row)
            .transpose()
    }

    pub fn mcp_deleted(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self.get_kv(&format!("mcp_deleted:{id}"))?.is_some())
    }

    pub fn save_mcp(&self, record: &mut McpRecord) -> Result<(), StoreError> {
        record.revision = self.tx.query_row(
            "INSERT INTO mcp_servers (id, json, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET json=excluded.json,
             updated_at_ms=MAX(mcp_servers.updated_at_ms+1, excluded.updated_at_ms)
             RETURNING updated_at_ms",
            params![&record.config.id, serde_json::to_string(record)?, now_ms()],
            |row| row.get(0),
        )?;
        self.delete_kv(&mcp_status_key(&record.config.id))?;
        Ok(())
    }

    pub fn delete_mcp_server(&self, id: &str) -> Result<bool, StoreError> {
        let revision: Option<i64> = self.tx
            .query_row("DELETE FROM mcp_servers WHERE id=?1 RETURNING updated_at_ms", [id], |r| r.get(0))
            .optional()?;
        if let Some(revision) = revision {
            self.set_kv(&format!("mcp_deleted:{id}"), &Value::from(revision))?;
            self.delete_kv(&mcp_status_key(id))?;
        }
        Ok(revision.is_some())
    }

    pub fn memory_rows(&self) -> Result<Vec<MemoryRow>, StoreError> { read_memory_rows(self.tx, None, usize::MAX) }
    pub fn memory_row(&self, id: &str) -> Result<Option<MemoryRow>, StoreError> { Ok(read_memory_rows(self.tx, Some(id), 1)?.pop()) }

    pub fn memory_revision(&self, id: &str) -> Result<Option<i64>, StoreError> {
        query_one_opt(self.tx, "SELECT updated_at_ms FROM memory_items WHERE id = ?1", [id], |r| r.get(0))
    }

    pub fn write_memory(&self, item: &MemoryItem, expected_updated_at_ms: Option<i64>) -> Result<bool, StoreError> {
        if expected_updated_at_ms.is_some() && self.memory_revision(&item.id)? != expected_updated_at_ms {
            return Ok(false);
        }
        let tags_json = serde_json::to_string(&item.tags)?;
        let tags_text = item.tags.join(" ");
        let tx = self.tx;
        tx.prepare_cached(
            "INSERT INTO memory_items (id, namespace, title, content, tags_json, created_at_ms, updated_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET namespace = excluded.namespace, title = excluded.title,
               content = excluded.content, tags_json = excluded.tags_json,
               updated_at_ms = MAX(memory_items.updated_at_ms + 1, excluded.updated_at_ms)",
        )?.execute(params![item.id, item.namespace, item.title, item.content, tags_json, item.created_at_ms, item.updated_at_ms])?;
        tx.prepare_cached("DELETE FROM memory_fts WHERE id = ?1")?.execute(params![item.id])?;
        tx.prepare_cached("INSERT INTO memory_fts (id, namespace, title, content, tags) VALUES (?1, ?2, ?3, ?4, ?5)")?
            .execute(params![item.id, item.namespace, with_cjk_pairs(&item.title), with_cjk_pairs(&item.content), with_cjk_pairs(&tags_text)])?;
        let vec = compute_local_semantic_embedding(&format!("{} {} {}", item.title, item.content, tags_text));
        upsert_memory_embedding_conn(tx, &item.id, "local-trigram-128", &vec, item.updated_at_ms)?;
        Ok(true)
    }

    pub fn memory_snapshot(&self) -> Result<Vec<MemoryItem>, StoreError> {
        Store::list_memory_for_namespaces(self.tx, None, i64::MAX as usize)
    }

    pub fn delete_memory(&self, id: &str) -> Result<bool, StoreError> {
        let tx = self.tx;
        let n = tx.execute("DELETE FROM memory_items WHERE id = ?1", params![id])?;
        for sql in [
            "DELETE FROM memory_fts WHERE id = ?1",
            "DELETE FROM memory_embeddings WHERE memory_id = ?1",
            "DELETE FROM module_records WHERE kind = 'memory_meta' AND id = ?1",
        ] {
            tx.execute(sql, params![id])?;
        }
        Ok(n > 0)
    }

    fn set_product_setting(&self, name: &str, value: Value) -> Result<(), StoreError> {
        let raw = read_setting_record(name, |key| self.get_kv(key))?;
        let revision = next_product_setting_revision(raw.as_ref())?;
        self.set_kv(&format!("product_setting:{name}"), &serde_json::json!({
            "__nola_setting": true, "key": name, "value": value, "value_json": value.to_string(),
            "revision": revision, "deleted": false, "updated_at_ms": now_ms(),
        }))
    }

    pub fn set_kv(&self, key: &str, value: &Value) -> Result<(), StoreError> { upsert_kv_conn(self.tx, key, value) }
    pub fn get_kv(&self, key: &str) -> Result<Option<Value>, StoreError> {
        query_json_opt(self.tx, "SELECT value_json FROM kv WHERE key = ?1", params![key])
    }
    pub fn delete_kv(&self, key: &str) -> Result<bool, StoreError> {
        exec_affected(self.tx, "DELETE FROM kv WHERE key = ?1", params![key])
    }

    pub fn automation_occurrence(&self, automation: &str, key: &str) -> Result<Option<Value>, StoreError> {
        query_json_opt(
            self.tx,
            "SELECT json FROM module_records WHERE kind = 'automation_run'
             AND json_extract(json, '$.automation_id') = ?1 AND json_extract(json, '$.occurrence_key') = ?2 LIMIT 1",
            params![automation, key],
        )
    }

    pub fn next_queued_automation(&self, id: Option<&str>, now: i64) -> Result<Option<Value>, StoreError> {
        query_json_opt(
            self.tx,
            "SELECT json FROM module_records WHERE kind = 'automation_run' AND (?1 IS NULL OR id = ?1)
             AND json_extract(json, '$.status') IN ('queued','pending')
             AND COALESCE(json_extract(json, '$.next_retry_at_ms'), 0) <= ?2
             ORDER BY json_extract(json, '$.created_at_ms'), id LIMIT 1",
            params![id, now],
        )
    }

    pub fn list_module_records<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>, StoreError> {
        list_module_records_conn(self.tx, kind)
    }
    pub fn list_module_records_matching<T: DeserializeOwned>(
        &self, kind: &str, path: &str, owners: &[&str],
    ) -> Result<Vec<T>, StoreError> {
        list_module_records_matching_conn(self.tx, kind, path, owners)
    }
    pub fn list_module_record_ids(&self, kind: &str) -> Result<Vec<String>, StoreError> {
        query_vec(self.tx, "SELECT id FROM module_records WHERE kind = ?1", params![kind], |r| r.get(0))
    }
    pub fn get_module_record<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>, StoreError> {
        query_json_opt(self.tx, "SELECT json FROM module_records WHERE kind=?1 AND id=?2", params![kind, id])
    }

    pub fn put_module_record<T: Serialize>(&self, kind: &str, id: &str, record: &T) -> Result<(), StoreError> {
        if kind == "durable_task" {
            let value = serde_json::to_value(record)?;
            for field in ["parent_session_id", "session_id", "child_session_id"] {
                if let Some(owner) = value[field].as_str() {
                    if self.conversation_deleted(owner)? {
                        return Err(StoreError::Other("Task conversation was deleted".into()));
                    }
                }
            }
        }
        upsert_module_record_conn(self.tx, kind, id, record)
    }

    /// Put these documents in the place of what the index held under the same paths.
    pub fn put_source_documents(&self, source_id: &str, documents: &[(SourceDocument, Vec<DocChunkRecord>)]) -> Result<(), StoreError> {
        delete_source_paths_tx(self.tx, source_id, &documents.iter().map(|(document, _)| document.path.as_str()).collect::<Vec<_>>())?;
        let mut insert_file = self.tx.prepare_cached("INSERT INTO doc_files (source_id, path, stamp, chunks, note) VALUES (?1, ?2, ?3, ?4, ?5)")?;
        let mut insert_chunk = self.tx.prepare_cached(
            "INSERT INTO doc_chunks (id, source_id, path, chunk_index, content, sha256, updated_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        let mut insert_fts = self.tx.prepare_cached(
            "INSERT INTO doc_chunks_fts (id, source_id, path, content) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (document, chunks) in documents {
            insert_file.execute(params![source_id, document.path, document.stamp, document.chunks, document.note])?;
            for c in chunks {
                insert_chunk.execute(params![c.id, source_id, c.path, c.chunk_index, c.content, c.sha256, c.updated_at_ms])?;
                insert_fts.execute(params![c.id, source_id, with_cjk_pairs(&c.path), with_cjk_pairs(&c.content)])?;
            }
        }
        Ok(())
    }

    pub fn source_document_count(&self, source_id: &str) -> Result<usize, StoreError> {
        Ok(self.tx.query_row("SELECT COUNT(*) FROM doc_files WHERE source_id = ?1", params![source_id], |r| r.get::<_, i64>(0))? as usize)
    }

    pub fn delete_source_documents(&self, source_id: &str, paths: &[&str]) -> Result<(), StoreError> {
        if paths.is_empty() { return Ok(()); }
        delete_source_paths_tx(self.tx, source_id, paths)
    }

    pub fn delete_source_chunks(&self, id: &str) -> Result<usize, StoreError> { delete_source_chunks_tx(self.tx, id) }
    pub fn clear_bot_contexts(&self, bot_id: &str) -> Result<(), StoreError> {
        self.tx.execute(
            "DELETE FROM kv WHERE key >= 'bot_context:' AND key < 'bot_context;'
             AND json_extract(value_json, '$.bot_id') = ?1", [bot_id],
        )?;
        Ok(())
    }

    pub fn delete_module_record(&self, kind: &str, id: &str) -> Result<bool, StoreError> {
        exec_affected(self.tx, "DELETE FROM module_records WHERE kind = ?1 AND id = ?2", params![kind, id])
    }
}

/// Number of concurrent SQLite WAL read-only connections in `Store`'s reader pool.
const READ_POOL_SIZE: usize = 4;
static NEXT_STORE_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

/// Thread-safe handle to Nola v2's SQLite WAL store.
#[derive(Clone)]
pub struct Store {
    // Drop order invariant: `read_pool` MUST be declared before `conn` so that when the
    // last `Store` handle drops, all read-only WAL readers close first and the read-write
    // `conn` closes last, allowing SQLite to checkpoint the WAL cleanly into the main DB.
    read_pool: Arc<OnceLock<Vec<Mutex<Connection>>>>,
    read_pool_path: Option<std::path::PathBuf>,
    conn: Arc<Mutex<Connection>>,
    read_rr: Arc<AtomicUsize>,
    transcript_indexes: Arc<Mutex<session_history::TranscriptIndexes>>,
    poisoned: Arc<AtomicBool>,
    instance_id: u64,
}

impl Store {
    /// Unique monotonic identifier for this `Store` handle instance (used by in-memory caches).
    pub fn instance_id(&self) -> u64 {
        self.instance_id
    }

    /// Differs after every commit: the first number after one from another Store handle or process,
    /// the second after one of this handle, also from a thread in the background. A cache lookup
    /// must never queue behind a write or hold the writer during a rebuild.
    pub fn data_version(&self) -> Option<(i64, i64)> {
        let conn = self.conn.try_lock().ok()?;
        let number = |sql| conn.query_row(sql, [], |row| row.get(0)).ok();
        Some((number("PRAGMA main.data_version")?, number("SELECT total_changes()")?))
    }

    /// Open or create a persistent SQLite WAL database at `path`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        ensure_parent_dir(path)?;
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// A worker revalidating explicitly shared Bots must never initialize,
    /// migrate or acquire a writable connection to the owner's database.
    pub fn with_existing_read_snapshot<T>(
        path: &Path, read: impl FnOnce(&StoreSnapshot<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        let path = std::path::absolute(path)?;
        if !path.symlink_metadata()?.is_file() {
            return Err(StoreError::Other("Expected an existing database file".into()));
        }
        // macOS /var and /tmp are symlinks. Resolve only the parent so the
        // final component remains protected by SQLite's NOFOLLOW check.
        let parent = path.parent().ok_or_else(|| StoreError::Other("Missing database parent".into()))?;
        let name = path.file_name().ok_or_else(|| StoreError::Other("Missing database name".into()))?;
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let mut conn = Connection::open_with_flags(parent.canonicalize()?.join(name), flags)?;
        conn.execute_batch("PRAGMA busy_timeout = 15000; PRAGMA query_only = ON;")?;
        let tx = conn.transaction()?;
        if read_pragma_u32(&tx, "PRAGMA application_id;")? != NOLA_SQLITE_APPLICATION_ID
            || read_pragma_u32(&tx, "PRAGMA user_version;")? != NOLA_SQLITE_USER_VERSION
        {
            return Err(StoreError::IncompatibleSchema("Expected a Nola v2 database".into()));
        }
        let value = read(&StoreSnapshot(StoreTx { tx: &tx }))?;
        tx.commit()?;
        Ok(value)
    }

    /// Open an isolated in-memory database (for tests and ephemeral runs).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    /// On-disk location of the main database for resources scoped to this installation.
    pub fn database_path(&self) -> Result<Option<std::path::PathBuf>, StoreError> {
        self.with_conn(|conn| Ok(conn.path().filter(|path| !path.is_empty()).map(std::path::PathBuf::from)))
    }

    /// Returns true if both `Store` handles share the same underlying SQLite connection handle.
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.conn, &other.conn)
    }

    fn init(conn: Connection) -> Result<Self, StoreError> {
        conn.execute_batch("PRAGMA busy_timeout = 15000;")?;

        let app_id = read_pragma_u32(&conn, "PRAGMA application_id;")?;
        let user_ver = read_pragma_u32(&conn, "PRAGMA user_version;")?;

        if app_id != 0 && app_id != NOLA_SQLITE_APPLICATION_ID {
            return Err(StoreError::IncompatibleSchema(format!(
                "refusing to open foreign SQLite database with application_id 0x{app_id:08X} (expected 0x{NOLA_SQLITE_APPLICATION_ID:08X})"
            )));
        }
        if app_id == NOLA_SQLITE_APPLICATION_ID && user_ver == 1 {
            return Err(StoreError::IncompatibleSchema(
                "legacy Nola v1 database (user_version = 1) is unsupported by the Nola v2 baseline and was NOT modified; use a fresh v2 database path"
                    .into(),
            ));
        }
        if user_ver > NOLA_SQLITE_USER_VERSION {
            return Err(StoreError::IncompatibleSchema(format!(
                "database schema user_version {user_ver} is newer than supported version {NOLA_SQLITE_USER_VERSION}"
            )));
        }
        if app_id == NOLA_SQLITE_APPLICATION_ID && user_ver != NOLA_SQLITE_USER_VERSION {
            return Err(StoreError::IncompatibleSchema(format!(
                "incompatible Nola database schema user_version {user_ver} (expected {NOLA_SQLITE_USER_VERSION}); database was NOT modified"
            )));
        }
        if app_id == 0 && user_ver == 1 {
            return Err(StoreError::IncompatibleSchema(
                "legacy database (user_version = 1) is unsupported by the Nola v2 baseline and was NOT modified"
                    .into(),
            ));
        }
        let already_initialized_v2 =
            app_id == NOLA_SQLITE_APPLICATION_ID && user_ver == NOLA_SQLITE_USER_VERSION;
        if !already_initialized_v2 {
            let occupied: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*')",
                [],
                |row| row.get(0),
            )?;
            if occupied || user_ver != 0 {
                return Err(StoreError::IncompatibleSchema(
                    "refusing to initialize an unrecognized SQLite database".into(),
                ));
            }
        }

        conn.set_prepared_statement_cache_capacity(128);
        let journal_mode: String = conn.query_row("PRAGMA journal_mode = WAL;", [], |r| r.get(0))?;
        conn.execute_batch(
            "PRAGMA synchronous = NORMAL; PRAGMA wal_autocheckpoint = 2000;
             PRAGMA foreign_keys = ON; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -16000; PRAGMA mmap_size = 67108864;",
        )?;

        if !already_initialized_v2 {
            let schema_batch = format!(
                "BEGIN IMMEDIATE;
                 PRAGMA application_id = {NOLA_SQLITE_APPLICATION_ID};
                 PRAGMA user_version = {NOLA_SQLITE_USER_VERSION};
                 CREATE TABLE IF NOT EXISTS sessions (id TEXT PRIMARY KEY, title TEXT NOT NULL, workspace_root TEXT NOT NULL, model_connection TEXT, model_id TEXT, created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL);
                 CREATE INDEX IF NOT EXISTS idx_sessions_updated_at ON sessions (updated_at_ms DESC, id);
                 CREATE TABLE IF NOT EXISTS events (scope TEXT NOT NULL, seq INTEGER NOT NULL, kind TEXT NOT NULL, payload_json TEXT NOT NULL, created_at_ms INTEGER NOT NULL, PRIMARY KEY (scope, seq));
                 CREATE INDEX IF NOT EXISTS idx_events_scope_kind_seq ON events (scope, kind, seq DESC, created_at_ms);
                 CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(scope_id UNINDEXED, seq UNINDEXED, kind UNINDEXED, text, tokenize='unicode61');
                 CREATE TABLE IF NOT EXISTS event_watermarks (scope TEXT PRIMARY KEY, min_retained_seq INTEGER NOT NULL, max_seq INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS memory_items (id TEXT PRIMARY KEY, namespace TEXT NOT NULL, title TEXT NOT NULL, content TEXT NOT NULL, tags_json TEXT NOT NULL, created_at_ms INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL);
                 CREATE INDEX IF NOT EXISTS idx_memory_items_ns_updated ON memory_items (namespace, updated_at_ms DESC);
                 CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(id UNINDEXED, namespace, title, content, tags);
                 CREATE TABLE IF NOT EXISTS memory_embeddings (memory_id TEXT PRIMARY KEY, model TEXT NOT NULL, dims INTEGER NOT NULL, vector_blob BLOB NOT NULL, updated_at_ms INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS kv (key TEXT PRIMARY KEY, value_json TEXT NOT NULL, updated_at_ms INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS mcp_servers (id TEXT PRIMARY KEY, json TEXT NOT NULL, updated_at_ms INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS module_records (kind TEXT NOT NULL, id TEXT NOT NULL, json TEXT NOT NULL, updated_at_ms INTEGER NOT NULL, PRIMARY KEY (kind, id));
                 CREATE INDEX IF NOT EXISTS idx_module_records_kind_updated ON module_records (kind, updated_at_ms DESC);
                 CREATE INDEX IF NOT EXISTS idx_module_durable_task_parent ON module_records (json_extract(json, '$.parent_session_id')) WHERE kind = 'durable_task' AND json_valid(json);
                 CREATE INDEX IF NOT EXISTS idx_module_orch_run_conv ON module_records (json_extract(json, '$.conversation_id')) WHERE kind = 'orchestration_run' AND json_valid(json);
                 CREATE INDEX IF NOT EXISTS idx_module_orch_item_run ON module_records (json_extract(json, '$.run_id')) WHERE kind = 'orchestration_work_item' AND json_valid(json);
                 CREATE TABLE IF NOT EXISTS sync_changes (id TEXT PRIMARY KEY, scope TEXT NOT NULL, entity_kind TEXT NOT NULL, entity_id TEXT NOT NULL, payload_json TEXT NOT NULL, created_at_ms INTEGER NOT NULL, resolved INTEGER NOT NULL DEFAULT 0);
                 CREATE INDEX IF NOT EXISTS idx_sync_changes_pending ON sync_changes (resolved, created_at_ms ASC);
                 CREATE TABLE IF NOT EXISTS sync_cursors (peer_id TEXT PRIMARY KEY, cursor TEXT NOT NULL, updated_at_ms INTEGER NOT NULL);
                 CREATE TABLE IF NOT EXISTS doc_chunks (id TEXT PRIMARY KEY, source_id TEXT NOT NULL, path TEXT NOT NULL, chunk_index INTEGER NOT NULL, content TEXT NOT NULL, sha256 TEXT NOT NULL, updated_at_ms INTEGER NOT NULL);
                 CREATE INDEX IF NOT EXISTS idx_doc_chunks_source ON doc_chunks (source_id, path, chunk_index);
                 CREATE VIRTUAL TABLE IF NOT EXISTS doc_chunks_fts USING fts5(id UNINDEXED, source_id UNINDEXED, path, content, tokenize='unicode61');
                 CREATE TABLE IF NOT EXISTS code_files (workspace_root TEXT NOT NULL, rel_path TEXT NOT NULL, sha256 TEXT NOT NULL, language TEXT NOT NULL, line_count INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL, PRIMARY KEY (workspace_root, rel_path));
                 CREATE TABLE IF NOT EXISTS code_symbols (id TEXT PRIMARY KEY, workspace_root TEXT NOT NULL, rel_path TEXT NOT NULL, name TEXT NOT NULL, qualified_name TEXT NOT NULL, kind TEXT NOT NULL, language TEXT NOT NULL, start_line INTEGER NOT NULL, end_line INTEGER NOT NULL, signature TEXT NOT NULL);
                 CREATE INDEX IF NOT EXISTS idx_code_symbols_ws_file ON code_symbols (workspace_root, rel_path);
                 CREATE VIRTUAL TABLE IF NOT EXISTS code_symbols_fts USING fts5(id UNINDEXED, workspace_root UNINDEXED, rel_path, name, qualified_name, signature, tokenize='unicode61');
                 CREATE TABLE IF NOT EXISTS code_edges (workspace_root TEXT NOT NULL, from_symbol TEXT NOT NULL, to_symbol TEXT NOT NULL, rel_path TEXT NOT NULL, line INTEGER NOT NULL, edge_kind TEXT NOT NULL);
                 CREATE INDEX IF NOT EXISTS idx_code_edges_from ON code_edges (workspace_root, from_symbol);
                 CREATE INDEX IF NOT EXISTS idx_code_edges_to ON code_edges (workspace_root, to_symbol);
                 CREATE INDEX IF NOT EXISTS idx_code_edges_file ON code_edges (workspace_root, rel_path);
                 COMMIT;"
            );
            conn.execute_batch(&schema_batch)?;
        }
        // Derived data that older 2.x databases do not have yet. Older binaries ignore it.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS doc_files (source_id TEXT NOT NULL, path TEXT NOT NULL, stamp TEXT NOT NULL, chunks INTEGER NOT NULL, note TEXT, PRIMARY KEY (source_id, path)) WITHOUT ROWID;",
        )?;
        changes::install(&conn)?;

        let read_pool_path = if journal_mode.eq_ignore_ascii_case("wal") {
            conn.path()
                .filter(|p| !p.is_empty())
                .map(std::path::PathBuf::from)
        } else {
            None
        };
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            read_pool: Arc::new(OnceLock::new()),
            read_pool_path,
            read_rr: Arc::new(AtomicUsize::new(0)),
            transcript_indexes: Default::default(),
            poisoned: Arc::new(AtomicBool::new(false)),
            instance_id: NEXT_STORE_INSTANCE_ID.fetch_add(1, Ordering::Relaxed),
        })
    }

    fn check_write_fence(&self) -> Result<(), StoreError> {
        if self.poisoned.load(Ordering::SeqCst) {
            return Err(StoreError::Other(
                "store write fence active: connection poisoned after failed commit (query_only)"
                    .into(),
            ));
        }
        Ok(())
    }

    fn poison_connection(&self, conn: &Connection) {
        self.poisoned.store(true, Ordering::SeqCst);
        let _ = conn.execute_batch("PRAGMA query_only = ON;");
    }

    fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T, StoreError>) -> Result<T, StoreError> {
        let mut guard = self.conn.lock().map_err(|_| StoreError::Other("store mutex poisoned".into()))?;
        f(&mut guard)
    }

    fn get_read_pool(&self) -> &[Mutex<Connection>] {
        let Some(ref db_path) = self.read_pool_path else { return &[]; };
        self.read_pool.get_or_init(|| {
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
            (0..READ_POOL_SIZE).filter_map(|_| {
                let rc = Connection::open_with_flags(db_path, flags).ok()?;
                rc.set_prepared_statement_cache_capacity(128);
                rc.execute_batch(
                    "PRAGMA busy_timeout = 15000; PRAGMA query_only = ON; PRAGMA temp_store = MEMORY; PRAGMA cache_size = -8000; PRAGMA mmap_size = 67108864;",
                ).ok()?;
                Some(Mutex::new(rc))
            }).collect()
        }).as_slice()
    }

    /// Execute a pure read-only query on a round-robin WAL reader connection,
    /// probing non-blocking across all pool slots to avoid head-of-line blocking,
    /// and falling back seamlessly to the primary connection for `:memory:` databases
    /// or when the reader pool is empty.
    fn with_read_conn<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T, StoreError>) -> Result<T, StoreError> {
        let pool = self.get_read_pool();
        let len = pool.len();
        if len == 0 { return self.with_conn(f); }
        let start = self.read_rr.fetch_add(1, Ordering::Relaxed) % len;
        for offset in 0..len {
            match pool[(start + offset) % len].try_lock() {
                Ok(mut guard) => return f(&mut guard),
                Err(std::sync::TryLockError::WouldBlock) => continue,
                Err(std::sync::TryLockError::Poisoned(_)) => return Err(StoreError::Other("store read-pool mutex poisoned".into())),
            }
        }
        let mut guard = pool[start].lock().map_err(|_| StoreError::Other("store read-pool mutex poisoned".into()))?;
        f(&mut guard)
    }

    fn with_write_conn<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T, StoreError>) -> Result<T, StoreError> {
        self.check_write_fence()?;
        self.with_conn(f)
    }

    fn read_vec<T>(
        &self, sql: &str, params: impl rusqlite::Params,
        map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>, StoreError> {
        self.with_read_conn(|conn| query_vec(conn, sql, params, map))
    }

    fn read_opt<T>(
        &self, sql: &str, params: impl rusqlite::Params,
        map: impl FnOnce(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Option<T>, StoreError> {
        self.with_read_conn(|conn| query_one_opt(conn, sql, params, map))
    }

    fn read_json_opt<T: DeserializeOwned>(&self, sql: &str, params: impl rusqlite::Params) -> Result<Option<T>, StoreError> {
        self.with_read_conn(|conn| query_json_opt(conn, sql, params))
    }

    fn write_affected(&self, sql: &str, params: impl rusqlite::Params) -> Result<bool, StoreError> {
        self.with_write_conn(|conn| exec_affected(conn, sql, params))
    }

    fn write_exec(&self, sql: &str, params: impl rusqlite::Params) -> Result<(), StoreError> {
        self.with_write_conn(|conn| { conn.prepare_cached(sql)?.execute(params)?; Ok(()) })
    }

    fn run_write_tx<T>(&self, f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, StoreError>) -> Result<T, StoreError> {
        self.check_write_fence()?;
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let out = f(&tx)?;
            if let Err(e) = tx.commit() {
                let is_transient_lock = matches!(
                    e, rusqlite::Error::SqliteFailure(ffi_err, _)
                    if matches!(ffi_err.code, rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                );
                if !is_transient_lock { self.poison_connection(conn); }
                return Err(StoreError::Sqlite(e));
            }
            Ok(out)
        })
    }

    pub fn conversation_deleted(&self, id: &str) -> Result<bool, StoreError> {
        self.with_kv_snapshot(|get| conversation_deleted_in(get, id))
    }

    /// Read a page of keys in one snapshot without a variable SQL parameter list.
    pub fn get_kv_batch(&self, keys: &[String]) -> Result<HashMap<String, Value>, StoreError> {
        if keys.is_empty() { return Ok(HashMap::new()); }
        let rows = self.read_vec(
            "SELECT key, value_json FROM kv WHERE key IN (SELECT value FROM json_each(?1))",
            params![serde_json::to_string(keys)?], row_to_string_pair,
        )?;
        rows.into_iter().map(|(k, raw)| Ok((k, serde_json::from_str(&raw)?))).collect()
    }

    /// When these records were written and how long they are, without reading them.
    pub fn kv_stamps(&self, keys: &[String]) -> Result<HashMap<String, (i64, i64)>, StoreError> {
        if keys.is_empty() { return Ok(HashMap::new()); }
        Ok(self.read_vec(
            "SELECT key, updated_at_ms, octet_length(value_json) FROM kv WHERE key IN (SELECT value FROM json_each(?1))",
            params![serde_json::to_string(keys)?], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))),
        )?.into_iter().collect())
    }

    /// Look up related KV records against a single SQLite read snapshot.
    pub fn with_kv_snapshot<T>(
        &self, read: impl FnOnce(&dyn Fn(&str) -> Result<Option<Value>, StoreError>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.with_read_snapshot(|snapshot| read(&|key| snapshot.get_kv(key)))
    }

    pub fn with_read_snapshot<T>(
        &self, read: impl FnOnce(&StoreSnapshot<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.with_read_conn(|conn| {
            let tx = conn.transaction()?;
            let value = read(&StoreSnapshot(StoreTx { tx: &tx }))?;
            tx.commit()?;
            Ok(value)
        })
    }

    /// Execute multiple KV and module-record mutations inside a single atomic
    /// `BEGIN IMMEDIATE ... COMMIT` SQLite transaction so callers incur at most
    /// one WAL flush/fsync per logical commit instead of one per statement.
    pub fn with_write_tx<T>(&self, f: impl FnOnce(&StoreTx<'_>) -> Result<T, StoreError>) -> Result<T, StoreError> {
        self.run_write_tx(|tx| f(&StoreTx { tx }))
    }

    // --- Sessions ---

    fn bump_conversations_projection_tx(
        tx: &rusqlite::Transaction<'_>, mutation_type: &str, session_id: &str, ts: i64,
    ) -> Result<(), StoreError> {
        let payload_json = serde_json::json!({
            "conversation_id": session_id,
            "mutation": { "type": mutation_type, "conversation_id": session_id, "updated_at_ms": ts }
        }).to_string();
        insert_event_with_watermark_tx(
            tx, CONVERSATIONS_PROJECTION_SCOPE, "projection", &payload_json, None, ts, CONVERSATIONS_PROJECTION_CAP, false,
        )?;
        Ok(())
    }

    pub fn upsert_session(&self, session: &Session) -> Result<(), StoreError> { self.with_write_tx(|tx| tx.upsert_session(session)) }
    pub fn first_user_value<T>(
        &self,
        scope: &str,
        mut project: impl FnMut(i64, &Value) -> Option<T>,
    ) -> Result<Option<T>, StoreError> {
        self.with_read_conn(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT seq, payload_json FROM events WHERE scope = ?1
                 AND kind IN ('user_message','chat_user') ORDER BY seq",
            )?;
            let mut rows = stmt.query(params![scope])?;
            while let Some(row) = rows.next()? {
                let seq: i64 = row.get(0)?;
                let raw: String = row.get(1)?;
                let payload: Value = serde_json::from_str(&raw)?;
                if let Some(found) = project(seq, &payload) {
                    return Ok(Some(found));
                }
            }
            Ok(None)
        })
    }
    pub fn get_session(&self, id: &str) -> Result<Option<Session>, StoreError> { self.with_read_conn(|conn| get_session_conn(conn, id)) }
    pub fn all_session_ids(&self) -> Result<Vec<String>, StoreError> {
        self.with_read_conn(|conn| query_vec(conn, "SELECT id FROM sessions", [], |row| row.get(0)))
    }
    pub fn list_sessions(&self, limit: usize) -> Result<Vec<Session>, StoreError> { self.list_session_page(limit, 0, false) }
    /// Directory and resume views exclude owned expert conversations before applying their page limit.
    pub fn list_root_sessions(&self, limit: usize) -> Result<Vec<Session>, StoreError> { self.list_session_rows(limit, 0, true, true, false) }
    /// Returns true if `id` exists in `sessions` and passes the user-facing root conversation filter
    /// (excluding automation runs, subagent/durable-task children, fanout worktrees, and room-owned sessions).
    pub fn is_user_conversation_session(&self, id: &str) -> Result<bool, StoreError> {
        self.read_opt(
            &format!("SELECT 1 FROM sessions WHERE sessions.id = ?1 AND {SESSION_FILTER} LIMIT 1"),
            params![id, true, true, false],
            |_| Ok(()),
        )
        .map(|opt| opt.is_some())
    }
    pub fn list_session_page(&self, limit: usize, offset: usize, roots_only: bool) -> Result<Vec<Session>, StoreError> {
        self.conversation_page(limit.max(1), offset, roots_only, true)
    }
    /// Filter before LIMIT/OFFSET. Otherwise hidden automation sessions
    /// shorten a page and clients stop before reaching older conversations.
    pub fn conversation_page(
        &self, limit: usize, offset: usize, roots_only: bool, include_automation: bool,
    ) -> Result<Vec<Session>, StoreError> {
        self.read_vec(
            &format!("SELECT {SESSION_COLS} FROM sessions WHERE {SESSION_FILTER}
                      ORDER BY updated_at_ms DESC, id LIMIT ?1 OFFSET ?5"),
            params![limit as i64, roots_only, roots_only, include_automation && !roots_only, offset as i64],
            row_to_session,
        )
    }

    /// A bounded page and its metadata from one WAL snapshot. The message
    /// lookup uses the covering scope/kind index; it never reads a payload.
    pub fn conversation_directory_page(
        &self, limit: usize, offset: usize, roots_only: bool, include_automation: bool,
    ) -> Result<Vec<ConversationDirectoryEntry>, StoreError> {
        let rows = self.read_vec(
            &format!("SELECT page.*, m.value_json, c.value_json,
                        (SELECT MAX(created_at_ms) FROM events
                         WHERE scope = page.id AND kind IN ('user_message', 'chat_user', 'messaging_inbound')), n.value_json
                      FROM (SELECT {SESSION_COLS} FROM sessions WHERE {SESSION_FILTER}
                            ORDER BY updated_at_ms DESC, id LIMIT ?1 OFFSET ?5) page
                      LEFT JOIN kv m ON m.key = 'conv_meta:' || page.id
                      LEFT JOIN kv c ON c.key = 'conv_settings:' || page.id
                      LEFT JOIN kv n ON n.key = 'conv_knowledge:' || page.id
                      ORDER BY page.updated_at_ms DESC, page.id"),
            params![limit as i64, roots_only, roots_only, include_automation && !roots_only, offset as i64],
            |row| Ok((row_to_session(row)?, row.get::<_, Option<String>>(7)?, row.get::<_, Option<String>>(8)?, row.get(9)?, row.get::<_, Option<String>>(10)?)),
        )?;
        rows.into_iter().map(|(session, meta, settings, last_user_message_at_ms, knowledge)| {
            Ok(ConversationDirectoryEntry {
                session, last_user_message_at_ms,
                meta: meta.as_deref().map(serde_json::from_str).transpose()?.unwrap_or(Value::Null),
                settings: settings.as_deref().map(serde_json::from_str).transpose()?,
                knowledge: knowledge.as_deref().map(serde_json::from_str).transpose()?,
            })
        }).collect()
    }

    /// Bounded desktop directories include older pinned rows without changing resume order.
    pub fn list_root_directory(&self, limit: usize) -> Result<Vec<Session>, StoreError> { self.list_session_rows(limit, 0, true, true, true) }

    fn list_session_rows(
        &self, limit: usize, offset: usize, roots_only: bool, exclude_namespaced: bool, pins_first: bool,
    ) -> Result<Vec<Session>, StoreError> {
        let limit = limit.max(1);
        self.with_read_conn(|conn| {
            if pins_first {
                let pinned_ids: Vec<String> = query_vec(
                    conn,
                    "SELECT substr(key, 11) FROM kv WHERE key >= 'conv_meta:' AND key < 'conv_meta;'
                       AND json_extract(value_json, '$.isPinned') = 1",
                    [], |r| r.get(0),
                )?;
                if !pinned_ids.is_empty() {
                    let encoded = serde_json::to_string(&pinned_ids)?;
                    let pinned_rows = query_vec(
                        conn,
                        &format!("SELECT {SESSION_COLS} FROM sessions WHERE id IN (SELECT value FROM json_each(?1)) AND {SESSION_FILTER} ORDER BY updated_at_ms DESC, id"),
                        params![encoded, roots_only, exclude_namespaced, false], row_to_session,
                    )?;
                    let (mut out, remaining, non_pinned_offset) = if offset < pinned_rows.len() {
                        let taken: Vec<Session> = pinned_rows.into_iter().skip(offset).take(limit).collect();
                        let rem = limit.saturating_sub(taken.len());
                        (taken, rem, 0usize)
                    } else {
                        (Vec::new(), limit, offset - pinned_rows.len())
                    };
                    if remaining == 0 { return Ok(out); }
                    out.extend(query_vec(
                        conn,
                        &format!("SELECT {SESSION_COLS} FROM sessions WHERE sessions.id NOT IN (SELECT value FROM json_each(?6)) AND {SESSION_FILTER} ORDER BY updated_at_ms DESC, id LIMIT ?1 OFFSET ?5"),
                        params![remaining as i64, roots_only, exclude_namespaced, false, non_pinned_offset as i64, encoded],
                        row_to_session,
                    )?);
                    return Ok(out);
                }
            }
            query_vec(
                conn,
                &format!("SELECT {SESSION_COLS} FROM sessions WHERE {SESSION_FILTER} ORDER BY updated_at_ms DESC, id LIMIT ?1 OFFSET ?5"),
                params![limit as i64, roots_only, exclude_namespaced, false, offset as i64],
                row_to_session,
            )
        })
    }

    pub fn delete_session(&self, id: &str) -> Result<(), StoreError> { self.delete_session_tree(id).map(|_| ()) }

    /// Collect ownership and remove the entire tree under the same SQLite write lock.
    pub fn delete_session_tree(&self, id: &str) -> Result<Vec<String>, StoreError> {
        self.delete_session_trees(id, false, |_, _| Ok(()))
    }

    /// Delete the selected session ids and their descendants atomically. A
    /// native UUID can have multiple spellings but its task graph is shared.
    /// The callback authorizes deletion and retires domain work while all
    /// session records and handoff leases are still visible in this transaction.
    pub fn delete_conversation_tree(
        &self, id: &str,
        retire: impl FnOnce(&StoreTx<'_>, &[String]) -> Result<(), StoreError>,
    ) -> Result<Vec<String>, StoreError> {
        self.delete_session_trees(id, true, retire)
    }

    fn delete_session_trees(
        &self, id: &str, include_variants: bool,
        retire: impl FnOnce(&StoreTx<'_>, &[String]) -> Result<(), StoreError>,
    ) -> Result<Vec<String>, StoreError> {
        self.run_write_tx(|tx| {
            let mut queue = vec![id.to_owned()];
            if include_variants && nola_types::is_session_uuid(id) {
                queue.extend([id.to_ascii_lowercase(), id.to_ascii_uppercase()]);
                // Include any mixed-case native spelling. Read only matching
                // ids instead of decoding a capped page of whole sessions.
                queue.extend(query_vec(tx, "SELECT id FROM sessions WHERE id = ?1 COLLATE NOCASE",
                    [id], |row| row.get::<_, String>(0))?);
            }
            let mut children = HashMap::<String, Vec<String>>::new();
            let links = query_vec(
                tx,
                "SELECT json_extract(json,'$.parent_session_id'),
                        COALESCE(json_extract(json,'$.session_id'),json_extract(json,'$.child_session_id'))
                 FROM module_records WHERE kind='durable_task'
                 UNION ALL SELECT json_extract(value_json,'$'), substr(key,length('conversation_access_parent:')+1)
                 FROM kv WHERE key GLOB 'conversation_access_parent:*'",
                [],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?)),
            )?;
            for (parent, child) in links {
                if let (Some(parent), Some(child)) = (parent, child) {
                    if !child.is_empty() { children.entry(parent).or_default().push(child); }
                }
            }
            let (mut seen, mut deleted) = (HashSet::new(), Vec::new());
            while let Some(owner) = queue.pop() {
                if !seen.insert(owner.clone()) { continue; }
                queue.extend(children.remove(&owner).unwrap_or_default());
                deleted.push(owner);
            }
            retire(&StoreTx { tx }, &deleted)?;
            for owner in &deleted {
                tx.execute("DELETE FROM module_records WHERE kind='durable_task' AND json_extract(json,'$.parent_session_id')=?1", [owner])?;
                Self::delete_session_tx(tx, owner)?;
            }
            Ok(deleted)
        })
    }

    fn delete_session_tx(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<(), StoreError> {
        let proj_scope = format!("__proj__:{id}");
        let (exact_run_prefix, msg_admission_prefix) = (format!("exact_run_invocation:{id}:"), format!("msg_admission:{id}:"));
        let (exact_run_upper, msg_admission_upper) = (format!("{exact_run_prefix}\u{10FFFF}"), format!("{msg_admission_prefix}\u{10FFFF}"));
        let kv_keys: Vec<String> = [
            "session_state:", "todos:", "plan:", "product_setting:web_host_chat_session/",
            "current_run:", "embedded_turn:", "prepared_in_place_resend:", "prepared_edited_resend:",
            "session_draft:", "session_queue:", crate::conversation_access::HANDOFF_PREFIX,
            "session_meta:", "conv_meta:", "conv_knowledge:", "scheduled_sources:",
            "plan_mode:", "conv_perm:", "conv_settings:", "bot_context:",
        ].iter().map(|prefix| format!("{prefix}{id}")).collect();
        let ts = now_ms();
        let deleted = tx.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
        // New conversations may have a draft before their first persisted message.
        // Record explicit deletion so a delayed control patch cannot revive that draft.
        let tx_handle = StoreTx { tx };
        tx_handle.set_kv(&format!("conversation_tombstone:{id}"), &Value::from(ts))?;
        tx_handle.clear_conversation_goal(id)?;
        delete_paired_journals(tx, id)?;
        resources::delete_conversation_resources(tx, id)?;
        for sql in [
            "DELETE FROM events WHERE scope IN (?1, ?2)",
            "DELETE FROM events_fts WHERE scope_id IN (?1, ?2)",
            "DELETE FROM event_watermarks WHERE scope IN (?1, ?2)",
        ] {
            tx.execute(sql, params![id, proj_scope])?;
        }
        tx.execute(
            "DELETE FROM kv WHERE key IN (SELECT value FROM json_each(?1))",
            params![serde_json::to_string(&kv_keys)?],
        )?;
        // Session ids may contain ':'; a prefix deletion could also remove
        // resume state belonging to a different conversation.
        let mut remove_external = tx.prepare_cached("DELETE FROM kv WHERE key = ?1")?;
        for backend in nola_types::SUPPORTED_EXTERNAL_AGENTS {
            remove_external.execute([agent_sessions::key(id, backend.canonical_id)])?;
        }
        tx.execute(
            "DELETE FROM kv WHERE ((key >= ?1 AND key < ?2) OR (key >= ?3 AND key < ?4))
             AND (json_extract(value_json, '$.conversation_id')=?5
               OR (json_extract(value_json, '$.conversation_id') IS NULL AND
                   instr(substr(key,1+CASE WHEN key>=?1 AND key<?2 THEN length(?1) ELSE length(?3) END), ':')=0))",
            params![exact_run_prefix, exact_run_upper, msg_admission_prefix, msg_admission_upper, id],
        )?;
        if deleted > 0 { Self::bump_conversations_projection_tx(tx, "session_deleted", id, ts)?; }
        Ok(())
    }

    // --- Per-Scope Append-Only Events with Isolated Retention ---

    pub fn append_event(
        &self, scope: &str, kind: &str, payload: Value, max_events_per_scope: i64,
    ) -> Result<SessionEvent, StoreError> {
        self.with_write_tx(|tx| tx.append_event(scope, kind, payload, max_events_per_scope))
    }

    /// Full-text search across conversation transcript events (`events_fts`) with BM25 ranking.
    /// Chinese, Japanese and Korean words are looked for as they are written, and by their
    /// parts only when no chat has them.
    pub fn search_events_fts(&self, scope_id: Option<&str>, query: &str, limit: usize) -> Result<Vec<StoredEvent>, StoreError> {
        let trimmed = sanitize_search_query(query);
        if trimmed.is_empty() { return Ok(Vec::new()); }
        let limit = limit.max(1);
        self.with_read_conn(|conn| {
            let ranked = |phrases: bool| match build_fts5_or_query(&trimmed, phrases) {
                Some(fts_query) => query_events(
                    conn,
                    "SELECT e.scope, e.seq, e.kind, e.payload_json, e.created_at_ms
                     FROM events_fts f JOIN events e ON e.scope = f.scope_id AND e.seq = CAST(f.seq AS INTEGER)
                     WHERE events_fts MATCH ?1 AND (?2 IS NULL OR e.scope = ?2)
                     ORDER BY bm25(events_fts) ASC, e.created_at_ms DESC, e.seq DESC LIMIT ?3",
                    params![fts_query, scope_id, limit as i64],
                ),
                None => Ok(Vec::new()),
            };
            let mut out = ranked(true)?;
            // Messages from before the index knew such words are found by reading them.
            if !trimmed.is_ascii() && out.len() < limit {
                let read = if scope_id.is_some() {
                    query_events(
                        conn,
                        "SELECT e.scope, e.seq, e.kind, e.payload_json, e.created_at_ms
                         FROM events e
                         WHERE e.scope = ?1 AND e.payload_json LIKE ?2 ESCAPE '\\'
                         ORDER BY e.created_at_ms DESC, e.seq DESC LIMIT ?3",
                        params![scope_id, escape_like_pattern(&trimmed), limit as i64],
                    )?
                } else {
                    query_events(
                        conn,
                        "SELECT e.scope, e.seq, e.kind, e.payload_json, e.created_at_ms
                         FROM events_fts f JOIN events e ON e.scope = f.scope_id AND e.seq = CAST(f.seq AS INTEGER)
                         WHERE f.text LIKE ?1 ESCAPE '\\'
                         ORDER BY e.created_at_ms DESC, e.seq DESC LIMIT ?2",
                        params![escape_like_pattern(&trimmed), limit as i64],
                    )?
                };
                let known: HashSet<_> = out.iter().map(|e| (e.scope.clone(), e.seq)).collect();
                out.extend(read.into_iter().filter(|e| !known.contains(&(e.scope.clone(), e.seq))));
                out.truncate(limit);
            }
            if out.is_empty() && trimmed.contains(is_cjk_char) { out = ranked(false)?; }
            Ok(out)
        })
    }

    /// Read an ordered slice of transcript events starting at `from_seq` (inclusive).
    pub fn read_event_range(&self, scope_id: &str, from_seq: i64, limit: usize) -> Result<Vec<StoredEvent>, StoreError> {
        self.with_read_conn(|conn| query_events(
            conn,
            &format!("SELECT {EVENT_COLS} FROM events WHERE scope = ?1 AND seq >= ?2 ORDER BY seq ASC LIMIT ?3"),
            params![scope_id, from_seq, limit.max(1) as i64],
        ))
    }

    pub fn latest_event_sequence(&self, scope: &str) -> Result<i64, StoreError> {
        self.with_read_conn(|conn| latest_event_sequence_conn(conn, scope))
    }

    /// The latest event of one of these kinds.
    pub fn last_event(&self, scope: &str, kinds: &[&str]) -> Result<Option<SessionEvent>, StoreError> {
        let kinds = serde_json::to_string(kinds)?;
        self.with_read_conn(|conn| Ok(query_events(
            conn, &format!("SELECT {EVENT_COLS} FROM events WHERE scope = ?1 AND kind IN (SELECT value FROM json_each(?2)) ORDER BY seq DESC LIMIT 1"),
            params![scope, kinds],
        )?.pop()))
    }

    pub fn count_events(&self, scope: &str) -> Result<usize, StoreError> {
        let count: i64 = self.read_opt("SELECT COUNT(*) FROM events WHERE scope = ?1", params![scope], |r| r.get(0))?.unwrap_or(0);
        Ok(count.max(0) as usize)
    }

    /// The summaries that replaced earlier messages, made on request or by the engine. The engine also reports when it
    /// only shortened the results of tools; that is no summary.
    pub fn count_summaries(&self, scope: &str) -> Result<usize, StoreError> {
        let count: i64 = self.read_opt("SELECT COUNT(*) FROM events WHERE scope = ?1 AND (kind = 'compaction_marker'
            OR kind = 'compacted' AND json_extract(payload_json, '$.summary_messages') > 0)", params![scope], |r| r.get(0))?.unwrap_or(0);
        Ok(count.max(0) as usize)
    }

    pub fn events_after(&self, scope: &str, after_seq: i64, limit: usize) -> Result<EventPage, StoreError> {
        self.with_read_conn(|conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
            let Some((min_retained, max_seq)) = query_one_opt(
                &tx, "SELECT min_retained_seq, max_seq FROM event_watermarks WHERE scope = ?1",
                params![scope], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
            )? else {
                return Ok(EventPage::Events(Vec::new()));
            };
            if after_seq > 0 && after_seq.saturating_add(1) < min_retained {
                return Ok(EventPage::ResyncRequired { earliest_retained_seq: min_retained, latest_seq: max_seq });
            }
            let out = query_events(
                &tx, &format!("SELECT {EVENT_COLS} FROM events WHERE scope = ?1 AND seq > ?2 ORDER BY seq ASC LIMIT ?3"),
                params![scope, after_seq, limit.max(1) as i64],
            )?;
            Ok(EventPage::Events(out))
        })
    }

    // --- FTS5 Long-Term Memory ---

    pub fn memory_by_id(&self, id: &str) -> Result<Option<MemoryItem>, StoreError> {
        self.read_opt(&format!("SELECT {MEMORY_COLS} FROM memory_items WHERE id = ?1"), [id], row_to_memory_item)
    }
    pub fn upsert_memory(&self, item: &MemoryItem) -> Result<(), StoreError> { self.write_memory(item, None).map(|_| ()) }
    fn write_memory(&self, item: &MemoryItem, expected_updated_at_ms: Option<i64>) -> Result<bool, StoreError> {
        self.with_write_tx(|tx| tx.write_memory(item, expected_updated_at_ms))
    }

    pub fn search_memory(&self, query: &str, namespace: Option<&str>, limit: usize) -> Result<Vec<MemoryItem>, StoreError> {
        let namespaces = namespace.map(|ns| [ns]);
        Ok(self.search_memory_scored(query, namespaces.as_ref().map(|a| a.as_slice()), limit)?
            .into_iter().map(|(item, _)| item).collect())
    }

    /// Hybrid bilingual (CJK 2-gram + ASCII prefix/FTS5 BM25) memory search returning
    /// `(MemoryItem, normalized_relevance_score)` where `score` is in `(0.0, 1.0]`.
    pub fn search_memory_scored(
        &self, query: &str, namespaces: Option<&[&str]>, limit: usize,
    ) -> Result<Vec<(MemoryItem, f64)>, StoreError> {
        let trimmed = sanitize_search_query(query);
        let cap = limit.max(1);
        self.with_read_conn(|conn| {
            if trimmed.is_empty() {
                return Ok(Self::list_memory_for_namespaces(conn, namespaces, cap)?.into_iter().map(|m| (m, 1.0)).collect());
            }
            // Literal path/escape queries must match verbatim via escaped LIKE so `a\fooXbar` never matches `a\foo%bar`.
            if !trimmed.contains(char::is_whitespace) && trimmed.contains('\\') {
                let (ns_clause, limit_idx, params_vec) =
                    build_filtered_text_params(escape_like_pattern(&trimmed), "namespace", namespaces, Some(cap as i64));
                let sql = format!(
                    "SELECT {MEMORY_COLS} FROM memory_items
                     WHERE (title LIKE ?1 ESCAPE '\\' OR content LIKE ?1 ESCAPE '\\' OR tags_json LIKE ?1 ESCAPE '\\'){ns_clause}
                     ORDER BY updated_at_ms DESC LIMIT ?{limit_idx}"
                );
                return Ok(query_vec(conn, &sql, params_from_iter(params_vec.iter()), row_to_memory_item)?
                    .into_iter().map(|m| (m, 1.0)).collect());
            }

            let (ascii_terms, cjk_terms) = extract_bilingual_terms(&trimmed);
            if ascii_terms.is_empty() && cjk_terms.is_empty() {
                return Ok(Self::list_memory_for_namespaces(conn, namespaces, cap)?.into_iter().map(|m| (m, 0.5)).collect());
            }

            let candidate_cap = cap.saturating_mul(4).clamp(24, 160);
            let mut by_id: HashMap<String, (MemoryItem, f64)> = HashMap::new();

            // Channel A: SQLite FTS5 BM25 with prefix matching on word tokens.
            if let Some(fts_query) = build_bilingual_fts_query(&trimmed, &ascii_terms) {
                let (ns_clause, limit_idx, params_vec) =
                    build_filtered_text_params(fts_query, "m.namespace", namespaces, Some(candidate_cap as i64));
                let sql = format!(
                    "SELECT {MEMORY_M_COLS}, bm25(memory_fts) FROM memory_fts f
                     JOIN memory_items m ON m.id = f.id WHERE memory_fts MATCH ?1{ns_clause}
                     ORDER BY bm25(memory_fts) ASC, m.updated_at_ms DESC LIMIT ?{limit_idx}"
                );
                if let Ok(mut stmt) = conn.prepare_cached(&sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(params_vec.iter()), |r| {
                        Ok((row_to_memory_item(r)?, r.get::<_, f64>(7).unwrap_or(-0.5)))
                    }) {
                        for (item, bm25_raw) in rows.flatten() {
                            by_id.insert(item.id.clone(), (item, bm25_to_normalized_score(bm25_raw)));
                        }
                    }
                }
            }

            // Channel B: CJK bigram + substring candidate recall.
            let mut probe_terms: Vec<&str> = cjk_terms.iter().take(16).map(String::as_str).collect();
            if by_id.len() < cap {
                for t in &ascii_terms {
                    if probe_terms.len() < 16 && t.len() >= 3 { probe_terms.push(t.as_str()); }
                }
            }
            if !probe_terms.is_empty() {
                let mut like_clauses = Vec::with_capacity(probe_terms.len());
                let mut params_vec = Vec::new();
                for term in &probe_terms {
                    let p_idx = params_vec.len() + 1;
                    params_vec.push(rusqlite::types::Value::Text(escape_like_pattern(term)));
                    like_clauses.push(format!(
                        "(lower(title) LIKE ?{p_idx} ESCAPE '\\' OR lower(content) LIKE ?{p_idx} ESCAPE '\\' OR lower(tags_json) LIKE ?{p_idx} ESCAPE '\\')"
                    ));
                }
                let (ns_clause, ns_params) = build_in_filter_sql("namespace", namespaces, params_vec.len() + 1);
                params_vec.extend(ns_params);
                let limit_idx = params_vec.len() + 1;
                params_vec.push(rusqlite::types::Value::Integer(candidate_cap as i64));
                let sql = format!(
                    "SELECT {MEMORY_COLS} FROM memory_items WHERE ({}){ns_clause} ORDER BY updated_at_ms DESC LIMIT ?{limit_idx}",
                    like_clauses.join(" OR ")
                );
                if let Ok(mut stmt) = conn.prepare_cached(&sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(params_vec.iter()), row_to_memory_item) {
                        for item in rows.flatten() { by_id.entry(item.id.clone()).or_insert((item, 0.0)); }
                    }
                }
            }

            // Re-score every candidate with unified bilingual field overlap + FTS5 fusion.
            let mut scored: Vec<(MemoryItem, f64)> = by_id.into_values().filter_map(|(item, fts_score)| {
                let fused = fuse_bilingual_scores(fts_score, score_memory_bilingual_overlap(&item, &trimmed, &ascii_terms, &cjk_terms));
                (fused > 0.05).then_some((item, fused))
            }).collect();
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.0.updated_at_ms.cmp(&a.0.updated_at_ms)));
            scored.truncate(cap);
            Ok(scored)
        })
    }

    fn list_memory_for_namespaces(conn: &Connection, namespaces: Option<&[&str]>, limit: usize) -> Result<Vec<MemoryItem>, StoreError> {
        let (ns_clause, ns_params) = build_in_filter_sql("namespace", namespaces, 1);
        let sql = format!("SELECT {MEMORY_COLS} FROM memory_items WHERE 1=1{ns_clause} ORDER BY updated_at_ms DESC, id LIMIT {}", limit.max(1));
        query_vec(conn, &sql, params_from_iter(ns_params.iter()), row_to_memory_item)
    }

    pub fn memory_rows(&self) -> Result<Vec<MemoryRow>, StoreError> { self.memory_window(usize::MAX) }
    pub fn memory_window(&self, limit: usize) -> Result<Vec<MemoryRow>, StoreError> { self.with_read_conn(|conn| read_memory_rows(conn, None, limit)) }
    pub fn memory_row(&self, id: &str) -> Result<Option<MemoryRow>, StoreError> { self.with_read_conn(|conn| Ok(read_memory_rows(conn, Some(id), 1)?.pop())) }
    /// A complete management snapshot, separate from bounded model recall.
    pub fn memory_snapshot(&self) -> Result<Vec<MemoryItem>, StoreError> {
        self.with_read_conn(|conn| Self::list_memory_for_namespaces(conn, None, i64::MAX as usize))
    }
    pub fn delete_memory(&self, id: &str) -> Result<bool, StoreError> { self.with_write_tx(|tx| tx.delete_memory(id)) }

    /// Backfill local semantic embeddings for any `memory_items` missing a `memory_embeddings` row.
    pub fn backfill_missing_memory_embeddings(&self) -> Result<usize, StoreError> {
        self.run_write_tx(|tx| {
            let missing = query_vec(
                tx,
                &format!("SELECT {MEMORY_M_COLS} FROM memory_items m LEFT JOIN memory_embeddings e ON e.memory_id = m.id WHERE e.memory_id IS NULL LIMIT 2000"),
                [], row_to_memory_item,
            )?;
            let ts = now_ms();
            for item in &missing {
                let vec = compute_local_semantic_embedding(&format!("{} {} {}", item.title, item.content, item.tags.join(" ")));
                upsert_memory_embedding_conn(tx, &item.id, "local-trigram-128", &vec, ts)?;
            }
            Ok(missing.len())
        })
    }

    /// Hybrid FTS5 BM25 + Vector Cosine Reciprocal Rank Fusion (`k = 60`) search over `memory_items`.
    pub fn hybrid_search_memories_rrf(
        &self, namespaces: Option<&[&str]>, query: &str, query_vec: Option<&[f32]>, limit: usize,
    ) -> Result<Vec<(MemoryItem, f64)>, StoreError> {
        let cap = limit.max(1);
        let lexical = self.search_memory_scored(query, namespaces, cap.saturating_mul(4).clamp(16, 120))?;
        self.fuse_memory_hits(namespaces, query, query_vec, cap, &lexical)
    }

    /// Keep lexical scores for context selection without running FTS twice.
    /// Passing an empty `namespaces` slice searches across all namespaces.
    pub fn memory_recall_candidates(&self, namespaces: &[&str], query: &str, cap: usize) -> Result<Vec<(MemoryItem, f64)>, StoreError> {
        let ns_filter = (!namespaces.is_empty()).then_some(namespaces);
        let lexical = self.search_memory_scored(query, ns_filter, cap.saturating_mul(4).clamp(16, 120))?;
        let fused = self.fuse_memory_hits(ns_filter, query, None, cap, &lexical).unwrap_or_default();
        let mut candidates: HashMap<_, _> = lexical.into_iter().take(cap).map(|pair| (pair.0.id.clone(), pair)).collect();
        for (item, rrf) in fused {
            let semantic = (rrf * 22.0).clamp(0.22, 0.90);
            let (_, score) = candidates.entry(item.id.clone()).or_insert((item, semantic));
            if semantic > *score { *score = (*score + semantic * 0.35).min(1.0); }
        }
        Ok(candidates.into_values().collect())
    }

    fn fuse_memory_hits(
        &self, namespaces: Option<&[&str]>, query: &str, query_vec: Option<&[f32]>,
        cap: usize, lexical_hits: &[(MemoryItem, f64)],
    ) -> Result<Vec<(MemoryItem, f64)>, StoreError> {
        let candidate_k = cap.saturating_mul(4).clamp(16, 120);
        let owned_qvec;
        let qvec: &[f32] = match query_vec {
            Some(v) if !v.is_empty() => v,
            _ => { owned_qvec = compute_local_semantic_embedding(query); &owned_qvec }
        };
        let vector_hits: Vec<(MemoryItem, f32)> = self.with_read_conn(|conn| {
            let (ns_clause, ns_params) = build_in_filter_sql("m.namespace", namespaces, 2);
            let sql = format!(
                "SELECT {MEMORY_M_COLS}, e.vector_blob FROM memory_embeddings e
                 JOIN memory_items m ON m.id = e.memory_id WHERE e.dims = ?1{ns_clause}
                 ORDER BY m.updated_at_ms DESC LIMIT 2000"
            );
            let mut all_params = Vec::with_capacity(ns_params.len() + 1);
            all_params.push(rusqlite::types::Value::Integer(qvec.len() as i64));
            all_params.extend(ns_params);
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt.query_map(params_from_iter(all_params.iter()), |row| Ok((row_to_memory_item(row)?, row.get::<_, Vec<u8>>(7)?)))?;
            let mut scored: Vec<_> = rows.flatten().filter_map(|(item, blob)| {
                let sim = cosine_similarity_le_blob(qvec, &blob);
                (sim > 0.14).then_some((item, sim))
            }).collect();
            scored.sort_by(|a, b| b.1.total_cmp(&a.1));
            scored.truncate(candidate_k);
            Ok(scored)
        })?;

        const RRF_K: f64 = 60.0;
        let mut by_id: HashMap<String, (MemoryItem, f64)> = lexical_hits.iter().enumerate()
            .map(|(rank, (item, _))| (item.id.clone(), (item.clone(), 1.0 / (RRF_K + (rank + 1) as f64))))
            .collect();
        for (rank, (item, sim)) in vector_hits.into_iter().enumerate() {
            let contrib = (1.0 / (RRF_K + (rank + 1) as f64)) * (0.75 + 0.5 * (sim as f64));
            by_id.entry(item.id.clone()).and_modify(|e| e.1 += contrib).or_insert((item, contrib));
        }
        let mut merged: Vec<_> = by_id.into_values().collect();
        merged.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| b.0.updated_at_ms.cmp(&a.0.updated_at_ms)));
        merged.truncate(cap);
        Ok(merged)
    }

    // --- KV Settings / Model Config ---

    pub fn get_product_setting(&self, name: &str) -> Option<Value> {
        let raw = self.get_kv(&format!("product_setting:{name}")).ok()??;
        unwrap_product_setting_value(&raw).cloned()
    }

    fn set_product_setting(&self, name: &str, value: Value) -> Result<(), StoreError> {
        self.with_write_tx(|tx| tx.set_product_setting(name, value))
    }

    /// Read the user-configured global auto-compaction trigger percentage (`50..=92`).
    pub fn get_auto_compact_percent(&self) -> Option<u8> {
        let raw = read_setting_record(COMPACT_SETTING, |key| self.get_kv(key)).ok()??;
        compaction_setting_percent(COMPACT_SETTING, unwrap_product_setting_value(&raw)?).ok()
    }

    /// Persist the global auto-compaction trigger percentage (`50..=92`).
    pub fn set_auto_compact_percent(&self, percent: u8) -> Result<u8, StoreError> {
        let clamped = nola_types::effective_auto_compact_percent(u64::from(percent));
        self.set_product_setting(COMPACT_SETTING, Value::from(clamped))?;
        Ok(clamped)
    }

    /// Return the timestamp (epoch ms) of the most recent user input event in a conversation.
    pub fn last_user_message_at_ms(&self, session_id: &str) -> Result<Option<i64>, StoreError> {
        Ok(self.read_opt(
            "SELECT MAX(created_at_ms) FROM events WHERE scope = ?1 AND kind IN ('user_message', 'chat_user', 'messaging_inbound')",
            params![session_id], |r| r.get::<_, Option<i64>>(0),
        )?.flatten())
    }

    /// Batch lookup of exact per-scope transcript revision stamps and raw activity counts
    /// in a single WAL reader snapshot, avoiding N+1 per-session queries in list views.
    pub fn batch_transcript_scope_revisions(&self, scopes: &[String]) -> Result<HashMap<String, ((i64, i64), usize)>, StoreError> {
        if scopes.is_empty() { return Ok(HashMap::new()); }
        let encoded = serde_json::to_string(scopes)?;
        self.with_read_conn(|conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
            let ev_map: HashMap<String, (i64, i64, i64)> = query_vec(
                &tx,
                "SELECT scope, COUNT(*), COALESCE(MAX(seq), 0), COALESCE(MAX(created_at_ms), 0)
                 FROM events WHERE scope IN (SELECT value FROM json_each(?1)) GROUP BY scope",
                params![encoded], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?))),
            )?.into_iter().collect();
            let wm_map: HashMap<String, (i64, i64)> = query_vec(
                &tx,
                "SELECT scope, min_retained_seq, max_seq FROM event_watermarks WHERE scope IN (SELECT value FROM json_each(?1))",
                params![encoded], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))),
            )?.into_iter().collect();
            let kv_rows = query_vec(
                &tx,
                "SELECT key, updated_at_ms FROM kv
                 WHERE (key >= 'remote_sub_req:' AND key < 'remote_sub_req;')
                    OR (key >= 'remote_sub_receipt:' AND key < 'remote_sub_receipt;')
                    OR (key >= 'remote_sub_req_digest:' AND key < 'remote_sub_req_digest;')
                    OR (key >= 'msg_admission:' AND key < 'msg_admission;')
                    OR (key >= 'conversation_tombstone:' AND key < 'conversation_tombstone;')",
                [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )?;
            let mut kv_map: HashMap<&str, (i64, i64)> = HashMap::new();
            if !kv_rows.is_empty() {
                let scope_set: HashSet<&str> = scopes.iter().map(String::as_str).collect();
                for (key, ts) in &kv_rows {
                    let matched = if let Some(rest) = key.strip_prefix("conversation_tombstone:") {
                        scope_set.get(rest).copied()
                    } else {
                        ["remote_sub_req:", "remote_sub_receipt:", "remote_sub_req_digest:", "msg_admission:"]
                            .iter().find_map(|p| key.strip_prefix(p))
                            .and_then(|rest| scope_set.iter().copied().find(|&s| {
                                rest.len() > s.len() && rest.starts_with(s) && rest.as_bytes()[s.len()] == b':'
                            }))
                    };
                    if let Some(scope) = matched {
                        let e = kv_map.entry(scope).or_insert((0, 0));
                        e.0 += 1;
                        e.1 = e.1.max(*ts);
                    }
                }
            }
            let mut out = HashMap::with_capacity(scopes.len());
            for scope in scopes {
                let (min_ret, wm_max) = wm_map.get(scope).copied().unwrap_or((0, 0));
                let (ev_cnt, ev_max_seq, ev_max_ts) = ev_map.get(scope).copied().unwrap_or((0, 0, 0));
                let (kv_cnt, kv_max_ts) = kv_map.get(scope.as_str()).copied().unwrap_or((0, 0));
                let mut bytes = [0u8; 56];
                for (i, w) in [min_ret, wm_max, ev_cnt, ev_max_seq, ev_max_ts, kv_cnt, kv_max_ts].iter().enumerate() {
                    bytes[i * 8..(i + 1) * 8].copy_from_slice(&w.to_le_bytes());
                }
                let hex = nola_types::sha256_hex(&bytes);
                let hi = u64::from_str_radix(&hex[0..16], 16).unwrap_or(0) as i64;
                let lo = u64::from_str_radix(&hex[16..32], 16).unwrap_or(0) as i64;
                out.insert(scope.clone(), ((hi, lo), (ev_cnt.max(0) + kv_cnt.max(0)) as usize));
            }
            Ok(out)
        })
    }

    /// Batch lookup of the most recent user input timestamp (epoch ms) for multiple conversations.
    pub fn last_user_message_timestamps_batch(&self, scopes: &[String]) -> Result<HashMap<String, i64>, StoreError> {
        if scopes.is_empty() { return Ok(HashMap::new()); }
        let rows = self.read_vec(
            "SELECT scope, MAX(created_at_ms) FROM events
             WHERE scope IN (SELECT value FROM json_each(?1)) AND kind IN ('user_message', 'chat_user', 'messaging_inbound')
             GROUP BY scope",
            params![serde_json::to_string(scopes)?],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?)),
        )?;
        Ok(rows.into_iter().filter_map(|(s, ts)| ts.map(|t| (s, t))).collect())
    }

    /// Read the user-configured auto-archive threshold in days (`0` = disabled, default `7`, `0..=365`).
    pub fn get_conversation_auto_archive_days(&self) -> u16 {
        self.get_product_setting(organization::ARCHIVE_DAYS)
            .and_then(|v| organization::archive_days(&v))
            .unwrap_or(organization::DEFAULT_ARCHIVE_DAYS)
    }

    /// Atomically write a JSON KV value only if the stored JSON object's `"revision"` field
    /// matches `expected_revision` (missing `"revision"` is treated as `0`).
    pub fn set_kv_cas_json_revision(&self, key: &str, value: &Value, expected_revision: Option<u64>) -> Result<bool, StoreError> {
        let raw = serde_json::to_string(value)?;
        let ts = now_ms();
        self.run_write_tx(|tx| {
            // A deleted chat with no checkpoint must not be recreated by its first late write.
            if let Some(id) = key.strip_prefix("session_state:") {
                if (StoreTx { tx }).conversation_deleted(id)? { return Ok(false); }
            }
            // Use SQLite json_extract directly to avoid reading and deserializing multi-MB
            // conversation history JSON on every 2-second streaming checkpoint.
            let existing: Option<Option<i64>> = query_one_opt(
                tx,
                "SELECT CAST(json_extract(value_json, '$.revision') AS INTEGER) FROM kv WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )?;
            let allowed = match (existing, expected_revision) {
                (None, None) | (None, Some(0)) => true,
                (None, Some(_)) | (Some(_), None) => false,
                (Some(rev_opt), Some(exp)) => rev_opt.and_then(|v| u64::try_from(v).ok()).unwrap_or(0) == exp,
            };
            if !allowed { return Ok(false); }
            upsert_kv_raw(tx, key, &raw, ts)?;
            Ok(true)
        })
    }

    pub fn set_kv(&self, key: &str, value: &Value) -> Result<(), StoreError> {
        let raw = serde_json::to_string(value)?;
        let ts = now_ms();
        self.with_write_conn(|conn| upsert_kv_raw(conn, key, &raw, ts))
    }

    pub fn get_kv(&self, key: &str) -> Result<Option<Value>, StoreError> {
        self.read_json_opt("SELECT value_json FROM kv WHERE key = ?1", params![key])
    }

    /// Consume an observed value without deleting a newer write from another process.
    pub fn delete_kv_if_unchanged(&self, key: &str, expected: &Value) -> Result<bool, StoreError> {
        self.write_affected("DELETE FROM kv WHERE key=?1 AND value_json=?2", params![key, serde_json::to_string(expected)?])
    }

    pub fn delete_kv(&self, key: &str) -> Result<bool, StoreError> {
        self.write_affected("DELETE FROM kv WHERE key = ?1", params![key])
    }

    /// List all KV entries whose key begins with `prefix` (case-sensitive, ordered by key).
    pub fn list_kv_prefix(&self, prefix: &str) -> Result<Vec<(String, Value)>, StoreError> {
        self.with_read_conn(|conn| {
            let rows = query_prefix_pairs(conn, "kv", "key", "value_json", prefix, None)?;
            Ok(rows.into_iter().filter_map(|(k, raw)| serde_json::from_str::<Value>(&raw).ok().map(|v| (k, v))).collect())
        })
    }

    // --- MCP Servers ---

    pub fn mcp_records(&self) -> Result<Vec<McpRecord>, StoreError> { self.with_read_conn(|conn| read_mcp_rows(conn)) }

    // --- Unified Generic Business-Module CRUD ---

    pub fn put_module_record<T: Serialize>(&self, kind: &str, id: &str, record: &T) -> Result<(), StoreError> {
        if kind == "durable_task" { return self.with_write_tx(|tx| tx.put_module_record(kind, id, record)); }
        self.with_write_conn(|conn| upsert_module_record_conn(conn, kind, id, record))
    }

    /// Register a new identity without replacing another source's contents or access policy.
    pub fn insert_module_record<T: Serialize>(&self, kind: &str, id: &str, record: &T) -> Result<bool, StoreError> {
        self.write_affected(
            "INSERT INTO module_records(kind,id,json,updated_at_ms) VALUES(?1,?2,?3,?4) ON CONFLICT(kind,id) DO NOTHING",
            params![kind, id, serde_json::to_string(record)?, now_ms()],
        )
    }

    /// Read, check and update one module record under the same SQLite writer lock.
    pub fn update_module_record<T: Serialize + DeserializeOwned>(
        &self, kind: &str, id: &str, update: impl FnOnce(&mut T) -> bool,
    ) -> Result<Option<T>, StoreError> {
        self.run_write_tx(|tx| {
            let Some(mut record): Option<T> = query_json_opt(
                tx, "SELECT json FROM module_records WHERE kind=?1 AND id=?2", params![kind, id],
            )? else { return Ok(None); };
            if !update(&mut record) { return Ok(None); }
            tx.execute(
                "UPDATE module_records SET json=?3, updated_at_ms=?4 WHERE kind=?1 AND id=?2",
                params![kind, id, serde_json::to_string(&record)?, now_ms()],
            )?;
            Ok(Some(record))
        })
    }

    pub fn get_module_record<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>, StoreError> {
        self.read_json_opt("SELECT json FROM module_records WHERE kind = ?1 AND id = ?2", params![kind, id])
    }

    /// Read only assessment arrays, never entire model catalogs or credentials.
    pub fn model_assessments(&self) -> Result<Vec<(String, Value)>, StoreError> {
        let rows = self.read_vec(
            "SELECT id, json_extract(json, '$.capability_assessments') FROM module_records
             WHERE kind='model_connection' AND json_array_length(json, '$.capability_assessments') > 0
             UNION ALL SELECT id, json FROM module_records a WHERE kind='model_assessments'
             AND NOT EXISTS (SELECT 1 FROM module_records r WHERE r.kind='model_connection' AND r.id=a.id)",
            [], row_to_string_pair,
        )?;
        rows.into_iter().map(|(id, raw)| Ok((id, serde_json::from_str(&raw)?))).collect()
    }

    /// Read each occurrence and its authoritative receipt in the same SQLite snapshot.
    pub fn automation_runs(&self, owner: Option<&str>, limit: u64) -> Result<Vec<Value>, StoreError> {
        let rows = self.read_vec(
            "SELECT json_set(r.json, '$.receipt', json_extract(k.value_json, '$.receipt'),
                    '$.notification_delivered', json(k.value_json -> '$.notification_delivered'))
             FROM module_records r LEFT JOIN kv k ON k.key = 'automation_exec_state:' || r.id
             WHERE r.kind = 'automation_run' AND (?1 IS NULL OR json_extract(r.json, '$.automation_id') = ?1)
             ORDER BY r.updated_at_ms DESC, r.id DESC LIMIT ?2",
            params![owner, limit.min(i64::MAX as u64)], |row| row.get::<_, String>(0),
        )?;
        rows.into_iter().map(|raw| Ok(serde_json::from_str(&raw)?)).collect()
    }

    pub fn pending_automation_ids(&self, after: Option<&str>, limit: u64) -> Result<Vec<String>, StoreError> {
        self.read_vec(
            "SELECT r.id FROM module_records r LEFT JOIN kv k ON k.key = 'automation_exec_state:' || r.id
             WHERE r.kind = 'automation_run' AND r.id > ?1
               AND (coalesce(json_extract(r.json, '$.status'), 'queued') IN ('queued','pending','running')
                    OR json_type(k.value_json, '$.receipt') = 'object')
               AND coalesce(json_extract(k.value_json, '$.notification_delivered'), 0) = 0
             ORDER BY r.id LIMIT ?2",
            params![after.unwrap_or_default(), limit.min(i64::MAX as u64)], |row| row.get(0),
        )
    }

    /// Polling requires identifiers only. Do not deserialize past job payloads,
    /// summaries, and artifacts for every live worker heartbeat.
    pub fn pending_worker_cancellations(
        &self, node_id: &str, token_id: &str, now_ms: i64,
    ) -> Result<Vec<String>, StoreError> {
        self.with_read_conn(|conn| query_vec(conn,
            "SELECT id FROM module_records WHERE kind='verify_job' AND json_valid(json)
             AND json_extract(json,'$.cancel_requested') = 1
             AND json_extract(json,'$.lease_expires_at_ms') > ?1
             AND json_extract(json,'$.claimed_by_node_id') = ?2
             AND coalesce(json_extract(json,'$.claimed_token_id'), ?3) = ?3
             AND json_extract(json,'$.status') IN ('running','cancelled')
             ORDER BY updated_at_ms DESC, id",
            params![now_ms, node_id, token_id], |row| row.get(0)))
    }

    pub fn list_module_records_matching<T: DeserializeOwned>(&self, kind: &str, path: &str, owners: &[&str]) -> Result<Vec<T>, StoreError> {
        if owners.is_empty() { return Ok(Vec::new()); }
        self.with_read_conn(|conn| list_module_records_matching_conn(conn, kind, path, owners))
    }

    pub fn list_module_records<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>, StoreError> {
        self.with_read_conn(|conn| list_module_records_conn(conn, kind))
    }

    /// Indexed B-tree range scan on `PRIMARY KEY (kind, id)` for records whose `id` starts with `id_prefix`.
    pub fn list_module_records_with_prefix<T: DeserializeOwned>(&self, kind: &str, id_prefix: &str) -> Result<Vec<T>, StoreError> {
        if id_prefix.is_empty() { return self.list_module_records(kind); }
        self.with_read_conn(|conn| {
            Ok(decode_module_records(kind, query_prefix_pairs(conn, "module_records", "id", "json", id_prefix, Some(("kind", kind)))?))
        })
    }

    pub fn delete_module_record(&self, kind: &str, id: &str) -> Result<bool, StoreError> {
        self.write_affected("DELETE FROM module_records WHERE kind = ?1 AND id = ?2", params![kind, id])
    }

    // --- Sync Engine (Changes & Peer Cursors) ---

    pub fn record_sync_change(&self, r: &SyncChangeRecord) -> Result<(), StoreError> {
        self.write_exec(
            "INSERT INTO sync_changes (id, scope, entity_kind, entity_id, payload_json, created_at_ms, resolved)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(id) DO UPDATE SET scope = excluded.scope, entity_kind = excluded.entity_kind,
               entity_id = excluded.entity_id, payload_json = excluded.payload_json,
               created_at_ms = excluded.created_at_ms, resolved = excluded.resolved",
            params![r.id, r.scope, r.entity_kind, r.entity_id, r.payload_json, r.created_at_ms, i64::from(r.resolved)],
        )
    }

    pub fn list_pending_sync_changes(&self, scope: Option<&str>, limit: usize) -> Result<Vec<SyncChangeRecord>, StoreError> {
        self.read_vec(
            "SELECT id, scope, entity_kind, entity_id, payload_json, created_at_ms, resolved
             FROM sync_changes WHERE resolved = 0 AND (?1 IS NULL OR scope = ?1)
             ORDER BY created_at_ms ASC, id ASC LIMIT ?2",
            params![scope, limit.max(1) as i64], row_to_sync_change,
        )
    }

    pub fn resolve_sync_change(&self, id: &str) -> Result<bool, StoreError> {
        self.write_affected("UPDATE sync_changes SET resolved = 1 WHERE id = ?1", params![id])
    }

    pub fn get_sync_cursor(&self, peer_id: &str) -> Result<Option<String>, StoreError> {
        self.read_opt("SELECT cursor FROM sync_cursors WHERE peer_id = ?1", params![peer_id], |r| r.get(0))
    }

    pub fn save_sync_cursor(&self, peer_id: &str, cursor: &str) -> Result<(), StoreError> {
        self.write_exec(
            "INSERT INTO sync_cursors (peer_id, cursor, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(peer_id) DO UPDATE SET cursor = excluded.cursor, updated_at_ms = excluded.updated_at_ms",
            params![peer_id, cursor, now_ms()],
        )
    }

    // --- Data Source Document Chunks FTS5 (RAG) ---

    /// What the index of a source holds, or `None` when an older Nola wrote it and left no such list.
    pub fn source_documents(&self, source_id: &str) -> Result<Option<Vec<SourceDocument>>, StoreError> {
        self.with_read_conn(|conn| {
            let listed = query_vec(conn, "SELECT path, stamp, chunks, note FROM doc_files WHERE source_id = ?1", params![source_id], |r| {
                Ok(SourceDocument { path: r.get(0)?, stamp: r.get(1)?, chunks: r.get(2)?, note: r.get(3)? })
            })?;
            let held: i64 = conn.query_row("SELECT COUNT(*) FROM doc_chunks WHERE source_id = ?1", params![source_id], |r| r.get(0))?;
            Ok((listed.iter().map(|document| document.chunks).sum::<i64>() == held).then_some(listed))
        })
    }

    pub fn search_doc_chunks(&self, source_ids: Option<&[String]>, query: &str, limit: usize) -> Result<Vec<DocChunkHit>, StoreError> {
        if source_ids.is_some_and(|ids| ids.is_empty()) { return Ok(Vec::new()); }
        let trimmed = sanitize_search_query(query);
        if trimmed.is_empty() { return Ok(Vec::new()); }
        let lim = limit.max(1) as i64;
        let query_chunks = |c: &Connection, col: &str, first: String, with_score: bool, build_sql: fn(&str, usize) -> String| {
            let (src_clause, limit_idx, vals) = build_filtered_text_params(first, col, source_ids, Some(lim));
            query_vec(c, &build_sql(&src_clause, limit_idx), params_from_iter(vals), |r| row_to_doc_chunk_hit(r, with_score))
        };
        self.with_read_conn(|conn| run_fts_with_like_fallback(
            conn, &trimmed, false,
            |c, fts_query| query_chunks(c, "d.source_id", fts_query, true, |src, lim_i| format!(
                "SELECT d.id, d.source_id, d.path, d.chunk_index, d.content, d.sha256, d.updated_at_ms, bm25(doc_chunks_fts)
                 FROM doc_chunks_fts f JOIN doc_chunks d ON d.id = f.id WHERE doc_chunks_fts MATCH ?1{src}
                 ORDER BY bm25(doc_chunks_fts) ASC, d.updated_at_ms DESC, d.chunk_index ASC LIMIT ?{lim_i}"
            )),
            |c, like_pat| query_chunks(c, "source_id", like_pat, false, |src, lim_i| format!(
                "SELECT id, source_id, path, chunk_index, content, sha256, updated_at_ms FROM doc_chunks
                 WHERE (path LIKE ?1 ESCAPE '\\' OR content LIKE ?1 ESCAPE '\\'){src}
                 ORDER BY updated_at_ms DESC, chunk_index ASC LIMIT ?{lim_i}"
            )),
        ))
    }

    // --- Code Memory (Tree-sitter AST Index & Call Graph) ---

    pub fn get_code_file_hashes(&self, workspace_root: &str) -> Result<HashMap<String, String>, StoreError> {
        Ok(self.read_vec(
            "SELECT rel_path, sha256 FROM code_files WHERE workspace_root = ?1",
            params![workspace_root], row_to_string_pair,
        )?.into_iter().collect())
    }

    pub fn replace_code_file_index(&self, file: &CodeFileRow, symbols: &[CodeSymbolRow], edges: &[CodeEdgeRow]) -> Result<(), StoreError> {
        self.run_write_tx(|tx| {
            tx.execute(
                "INSERT INTO code_files (workspace_root, rel_path, sha256, language, line_count, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(workspace_root, rel_path) DO UPDATE SET sha256 = excluded.sha256,
                   language = excluded.language, line_count = excluded.line_count, updated_at_ms = excluded.updated_at_ms",
                params![file.workspace_root, file.rel_path, file.sha256, file.language, file.line_count, file.updated_at_ms],
            )?;
            delete_code_file_index_rows_tx(tx, &file.workspace_root, &file.rel_path)?;
            let mut ins_sym = tx.prepare_cached(&format!("INSERT INTO code_symbols ({SYMBOL_COLS}) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)"))?;
            let mut ins_fts = tx.prepare_cached("INSERT INTO code_symbols_fts (id, workspace_root, rel_path, name, qualified_name, signature) VALUES (?1,?2,?3,?4,?5,?6)")?;
            for s in symbols {
                ins_sym.execute(params![s.id, file.workspace_root, file.rel_path, s.name, s.qualified_name, s.kind, s.language, s.start_line, s.end_line, s.signature])?;
                ins_fts.execute(params![s.id, file.workspace_root, with_cjk_pairs(&file.rel_path), with_cjk_pairs(&s.name), with_cjk_pairs(&s.qualified_name), with_cjk_pairs(&s.signature)])?;
            }
            drop((ins_sym, ins_fts));
            let mut ins_edge = tx.prepare_cached("INSERT INTO code_edges (workspace_root, from_symbol, to_symbol, rel_path, line, edge_kind) VALUES (?1,?2,?3,?4,?5,?6)")?;
            for e in edges {
                ins_edge.execute(params![file.workspace_root, e.from_symbol, e.to_symbol, file.rel_path, e.line, e.edge_kind])?;
            }
            Ok(())
        })
    }

    pub fn prune_missing_code_files(&self, workspace_root: &str, existing_rel_paths: &HashSet<String>) -> Result<usize, StoreError> {
        self.run_write_tx(|tx| {
            let indexed = query_vec(tx, "SELECT rel_path FROM code_files WHERE workspace_root = ?1", params![workspace_root], |r| r.get::<_, String>(0))?;
            let mut pruned = 0usize;
            for rel_path in indexed {
                if existing_rel_paths.contains(&rel_path) { continue; }
                delete_code_file_index_rows_tx(tx, workspace_root, &rel_path)?;
                tx.execute("DELETE FROM code_files WHERE workspace_root = ?1 AND rel_path = ?2", params![workspace_root, rel_path])?;
                pruned += 1;
            }
            Ok(pruned)
        })
    }

    pub fn search_code_symbols(&self, workspace_root: &str, query: &str, kind: Option<&str>, limit: usize) -> Result<Vec<CodeSymbolRow>, StoreError> {
        let trimmed = sanitize_search_query(query);
        let lim = limit.max(1) as i64;
        self.with_read_conn(|conn| {
            if trimmed.is_empty() {
                return query_vec(
                    conn,
                    &format!("SELECT {SYMBOL_COLS} FROM code_symbols WHERE workspace_root = ?1 AND (?2 IS NULL OR kind = ?2) ORDER BY rel_path ASC, start_line ASC LIMIT ?3"),
                    params![workspace_root, kind, lim], row_to_code_symbol,
                );
            }
            run_fts_with_like_fallback(
                conn, &trimmed, true,
                |c, fts_query| query_vec(
                    c,
                    &format!("SELECT {SYMBOL_S_COLS} FROM code_symbols_fts f JOIN code_symbols s ON s.id = f.id
                              WHERE code_symbols_fts MATCH ?1 AND s.workspace_root = ?2 AND (?3 IS NULL OR s.kind = ?3)
                              ORDER BY bm25(code_symbols_fts) ASC, s.rel_path ASC, s.start_line ASC LIMIT ?4"),
                    params![fts_query, workspace_root, kind, lim], row_to_code_symbol,
                ),
                |c, like_pat| query_vec(
                    c,
                    &format!("SELECT {SYMBOL_COLS} FROM code_symbols
                              WHERE workspace_root = ?1 AND (?2 IS NULL OR kind = ?2)
                                AND (name LIKE ?3 ESCAPE '\\' OR qualified_name LIKE ?3 ESCAPE '\\' OR signature LIKE ?3 ESCAPE '\\' OR rel_path LIKE ?3 ESCAPE '\\')
                              ORDER BY rel_path ASC, start_line ASC LIMIT ?4"),
                    params![workspace_root, kind, like_pat, lim], row_to_code_symbol,
                ),
            )
        })
    }

    pub fn list_code_edges_from(&self, workspace_root: &str, from_symbol: &str, limit: usize) -> Result<Vec<CodeEdgeRow>, StoreError> {
        self.list_code_edges(workspace_root, "from_symbol", from_symbol, limit)
    }

    pub fn list_code_edges_to(&self, workspace_root: &str, to_symbol: &str, limit: usize) -> Result<Vec<CodeEdgeRow>, StoreError> {
        self.list_code_edges(workspace_root, "to_symbol", to_symbol, limit)
    }

    fn list_code_edges(&self, workspace_root: &str, column: &str, symbol: &str, limit: usize) -> Result<Vec<CodeEdgeRow>, StoreError> {
        let sql = format!(
            "SELECT workspace_root, from_symbol, to_symbol, rel_path, line, edge_kind
             FROM code_edges WHERE workspace_root = ?1 AND {column} = ?2 ORDER BY rel_path ASC, line ASC LIMIT ?3"
        );
        self.read_vec(&sql, params![workspace_root, symbol, limit.max(1) as i64], row_to_code_edge)
    }

    pub fn code_index_stats(&self, workspace_root: &str) -> Result<CodeIndexStats, StoreError> {
        self.with_read_conn(|conn| {
            let (file_count, last_updated_at_ms): (i64, Option<i64>) = conn.query_row(
                "SELECT COUNT(*), MAX(updated_at_ms) FROM code_files WHERE workspace_root = ?1",
                params![workspace_root], |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let count = |table: &str| -> Result<i64, StoreError> {
                Ok(conn.query_row(&format!("SELECT COUNT(*) FROM {table} WHERE workspace_root = ?1"), params![workspace_root], |r| r.get(0))?)
            };
            Ok(CodeIndexStats { file_count, symbol_count: count("code_symbols")?, edge_count: count("code_edges")?, last_updated_at_ms })
        })
    }

    // --- Atomic WAL-Safe Backup & Validated Restore ---

    /// Atomically snapshot the live database (including active WAL frames) using `VACUUM INTO`
    /// into a sibling temp file, then atomically rename over `destination` on success.
    pub fn backup_to(&self, destination: &Path) -> Result<(), StoreError> {
        ensure_parent_dir(destination)?;
        let tmp_dest = temp_sibling_path(destination, "tmp")?;
        let tmp_str = tmp_dest.to_str().ok_or_else(|| StoreError::Other("non-UTF8 backup destination path".into()))?;
        let res: Result<(), StoreError> = (|| {
            self.with_conn(|conn| { conn.execute("VACUUM INTO ?1", params![tmp_str])?; Ok(()) })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp_dest, std::fs::Permissions::from_mode(0o600))?;
            }
            crate::vault::rename_with_windows_retry(&tmp_dest, destination)?;
            Ok(())
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp_dest);
            return Err(e);
        }
        Ok(())
    }
}

fn parse_setting_u64(v: &Value, allow_zero: bool) -> Option<u64> {
    v.as_u64()
        .or_else(|| v.as_i64().and_then(|n| (n > 0 || (allow_zero && n == 0)).then_some(n as u64)))
        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
}

fn sanitize_search_query(query: &str) -> String {
    query.chars().filter(|&c| c != '\0').collect::<String>().trim().to_string()
}

fn run_fts_with_like_fallback<T>(
    conn: &Connection, trimmed: &str, fallback_on_ascii: bool,
    run_fts: impl FnOnce(&Connection, String) -> Result<Vec<T>, StoreError>,
    run_like: impl FnOnce(&Connection, String) -> Result<Vec<T>, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let mut out = match build_fts5_or_query(trimmed, false) {
        Some(fts_query) => run_fts(conn, fts_query)?,
        None => Vec::new(),
    };
    if out.is_empty() && (fallback_on_ascii || !trimmed.is_ascii()) {
        out = run_like(conn, escape_like_pattern(trimmed))?;
    }
    Ok(out)
}

/// `unicode61` splits at spaces and punctuation, so a Chinese or Japanese clause is one
/// word to it. The index gets every pair of neighbouring characters besides the text:
/// "报销制度" also as "报销 销制 制度", and its last character alone for short questions.
fn with_cjk_pairs(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(is_cjk_char) { return text.into(); }
    let mut out = format!("{text}\n");
    // "VPN账号" is one word as well, so what stands next to such writing is repeated too.
    for word in text.split(is_fts_separator).filter(|word| word.contains(is_cjk_char)) {
        for (cjk, run) in word_runs(word) {
            if cjk {
                let chars: Vec<char> = run.chars().collect();
                for pair in chars.windows(2) { out.extend(pair); out.push(' '); }
                out.extend(chars.last());
            } else { out.push_str(run); }
            out.push('\n');
        }
    }
    out.into()
}

/// Chinese, Japanese and Korean writing (`true`) apart from the rest of a word.
fn word_runs(word: &str) -> Vec<(bool, &str)> {
    let (mut runs, mut start, mut cjk) = (Vec::new(), 0, word.starts_with(is_cjk_char));
    for (at, c) in word.char_indices() {
        if is_cjk_char(c) != cjk { runs.push((cjk, &word[start..at])); (start, cjk) = (at, !cjk); }
    }
    runs.push((cjk, &word[start..]));
    runs
}

fn is_fts_separator(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '：' | '，' | '。' | '；' | '、' | '！' | '？'
                | '（' | '）' | '【' | '】' | '《' | '》'
                | '“' | '”' | '‘' | '’' | '「' | '」'
        )
}

fn build_fts5_or_query(trimmed: &str, phrases: bool) -> Option<String> {
    let quoted = |word: &str| format!("\"{}\"", word.replace('"', "\"\""));
    let mut tokens = Vec::new();
    for (cjk, run) in trimmed.split(is_fts_separator).filter(|word| !word.is_empty()).flat_map(word_runs) {
        let chars: Vec<char> = run.chars().collect();
        let pairs = || chars.windows(2).map(|pair| pair.iter().collect::<String>());
        match chars.len() {
            _ if !cjk => tokens.push(quoted(run)),
            1 => tokens.push(quoted(run) + "*"),
            _ if phrases => tokens.push(quoted(&pairs().collect::<Vec<_>>().join(" "))),
            _ => tokens.extend(pairs().map(|pair| quoted(&pair))),
        }
    }
    // A long prompt would exceed the depth that FTS5 allows for an expression.
    tokens.truncate(48);
    (!tokens.is_empty()).then(|| tokens.join(" OR "))
}

fn build_bilingual_fts_query(trimmed: &str, ascii_terms: &[String]) -> Option<String> {
    let mut fts_tokens: Vec<String> = ascii_terms.iter().take(20).map(|tok| {
        let esc = tok.replace('"', "\"\"");
        if tok.len() >= 3 && tok.chars().all(|c| c.is_ascii_alphanumeric()) { format!("\"{esc}\"*") } else { format!("\"{esc}\"") }
    }).collect();
    // Include up to 4 raw non-ASCII whitespace segments so exact CJK terms also hit FTS5.
    for seg in trimmed.split_whitespace().filter(|s| !s.is_ascii() && !s.is_empty()).take(4) {
        fts_tokens.push(format!("\"{}\"", seg.replace('"', "\"\"")));
    }
    (!fts_tokens.is_empty()).then(|| fts_tokens.join(" OR "))
}

fn bm25_to_normalized_score(bm25_raw: f64) -> f64 {
    let mag = (-bm25_raw).max(0.0);
    (mag / (mag + 3.0)).clamp(0.18, 1.0)
}

fn fuse_bilingual_scores(fts_score: f64, overlap: f64) -> f64 {
    if fts_score > 0.0 && overlap > 0.0 {
        (fts_score.max(overlap) + 0.25 * fts_score.min(overlap)).min(1.0)
    } else if overlap > 0.0 { overlap } else { fts_score * 0.65 }
}

fn escape_like_pattern(trimmed: &str) -> String { format!("%{}%", escape_sql_like(trimmed)) }

fn extract_searchable_event_text(payload: &Value) -> String {
    const MAX_BYTES: usize = 32_768;
    const MAX_DEPTH: usize = 16;
    fn visit(val: &Value, depth: usize, out: &mut String) {
        if depth > MAX_DEPTH || out.len() >= MAX_BYTES { return; }
        match val {
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() || (t.starts_with("data:") && t.len() > 256) { return; }
                if !out.is_empty() { out.push(' '); }
                let remaining = MAX_BYTES.saturating_sub(out.len());
                if t.len() <= remaining { out.push_str(t); } else {
                    let mut end = remaining;
                    while end > 0 && !t.is_char_boundary(end) { end -= 1; }
                    out.push_str(&t[..end]);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    visit(item, depth + 1, out);
                    if out.len() >= MAX_BYTES { break; }
                }
            }
            Value::Object(map) => {
                for (k, v) in map {
                    if matches!(k.as_str(), "image_base64" | "audio_base64" | "data_url" | "base64" | "bytes_b64") { continue; }
                    visit(v, depth + 1, out);
                    if out.len() >= MAX_BYTES { break; }
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    visit(payload, 0, &mut out);
    out
}

fn is_cjk_char(c: char) -> bool {
    matches!(c as u32, 0x3005..=0x3007 | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0x20000..=0x323AF)
}

fn escape_sql_like(raw: &str) -> String {
    raw.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn build_filtered_text_params<S: AsRef<str>>(
    first: String, column: &str, values: Option<&[S]>, trailing_limit: Option<i64>,
) -> (String, usize, Vec<rusqlite::types::Value>) {
    let (clause, filter_params) = build_in_filter_sql(column, values, 2);
    let next_idx = 2 + filter_params.len();
    let mut vals = Vec::with_capacity(1 + filter_params.len() + usize::from(trailing_limit.is_some()));
    vals.push(rusqlite::types::Value::Text(first));
    vals.extend(filter_params);
    if let Some(lim) = trailing_limit { vals.push(rusqlite::types::Value::Integer(lim)); }
    (clause, next_idx, vals)
}

fn build_in_filter_sql<S: AsRef<str>>(column: &str, values: Option<&[S]>, start_param_idx: usize) -> (String, Vec<rusqlite::types::Value>) {
    let Some(list) = values.filter(|l| !l.is_empty()) else { return (String::new(), Vec::new()); };
    let params = list.iter().map(|s| rusqlite::types::Value::Text(s.as_ref().to_string())).collect();
    if list.len() == 1 { return (format!(" AND {column} = ?{start_param_idx}"), params); }
    let placeholders: Vec<String> = (0..list.len()).map(|i| format!("?{}", start_param_idx + i)).collect();
    (format!(" AND {column} IN ({})", placeholders.join(", ")), params)
}

/// Extract bilingual search terms `(ascii_words, cjk_bigrams_or_unigrams)` from arbitrary text.
/// Shared single source of truth across `nola-store`, `nola-modules`, and `nola-engine`.
pub fn extract_bilingual_terms(text: &str) -> (Vec<String>, Vec<String>) {
    const ASCII_STOP: &[&str] = &[
        "the", "and", "for", "with", "that", "this", "from", "into", "your", "have", "will",
        "what", "when", "where", "which", "about", "please", "could", "would", "should", "there",
        "their", "they", "them", "then", "than", "make", "just", "some", "more", "also", "been",
        "into", "onto", "over", "under", "very", "here", "does", "dont", "cant",
    ];
    const CJK_STOP_BIGRAMS: &[&str] = &[
        "一下", "一个", "这个", "那个", "什么", "怎么", "可以", "帮我", "请问", "我们", "你们",
        "他们", "如果", "因为", "所以", "但是", "还是", "或者", "已经", "现在", "今天", "就是",
        "不是", "没有", "需要", "想要", "知道", "看看", "觉得", "应该", "这样", "那样",
    ];
    let (mut ascii_seen, mut ascii_out, mut cjk_seen, mut cjk_out) = (HashSet::new(), Vec::new(), HashSet::new(), Vec::new());
    let (mut cur_ascii, mut cur_cjk) = (String::new(), Vec::<char>::new());

    let flush_ascii = |buf: &mut String, seen: &mut HashSet<String>, out: &mut Vec<String>| {
        if buf.is_empty() { return; }
        let lower = buf.to_lowercase();
        buf.clear();
        if lower.chars().count() >= 2 && !ASCII_STOP.contains(&lower.as_str()) && seen.insert(lower.clone()) { out.push(lower.clone()); }
        if lower.contains('_') || lower.contains('-') {
            for part in lower.split(|c| c == '_' || c == '-') {
                if part.chars().count() >= 2 && !ASCII_STOP.contains(&part) && seen.insert(part.to_string()) { out.push(part.to_string()); }
            }
        }
    };
    let flush_cjk = |run: &mut Vec<char>, seen: &mut HashSet<String>, out: &mut Vec<String>| {
        if run.len() == 1 {
            let s: String = run.iter().collect();
            if seen.insert(s.clone()) { out.push(s); }
        } else {
            for win in run.windows(2) {
                let bg: String = win.iter().collect();
                if !CJK_STOP_BIGRAMS.contains(&bg.as_str()) && seen.insert(bg.clone()) { out.push(bg); }
            }
        }
        run.clear();
    };

    for ch in text.chars() {
        if is_cjk_char(ch) {
            flush_ascii(&mut cur_ascii, &mut ascii_seen, &mut ascii_out);
            cur_cjk.push(ch);
        } else if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            flush_cjk(&mut cur_cjk, &mut cjk_seen, &mut cjk_out);
            cur_ascii.push(ch);
        } else {
            flush_ascii(&mut cur_ascii, &mut ascii_seen, &mut ascii_out);
            flush_cjk(&mut cur_cjk, &mut cjk_seen, &mut cjk_out);
        }
    }
    flush_ascii(&mut cur_ascii, &mut ascii_seen, &mut ascii_out);
    flush_cjk(&mut cur_cjk, &mut cjk_seen, &mut cjk_out);
    ascii_out.truncate(24);
    cjk_out.truncate(24);
    (ascii_out, cjk_out)
}

/// Bilingual token + CJK 2-gram Jaccard similarity in `[0.0, 1.0]`.
pub fn bilingual_jaccard(a: &str, b: &str) -> f32 {
    let to_set = |s: &str| {
        let (asc, cjk) = extract_bilingual_terms(s);
        asc.into_iter().chain(cjk).collect::<HashSet<_>>()
    };
    let (sa, sb) = (to_set(a), to_set(b));
    let union = sa.union(&sb).count() as f32;
    if union == 0.0 || sa.is_empty() || sb.is_empty() { 0.0 } else { sa.intersection(&sb).count() as f32 / union }
}

fn score_memory_bilingual_overlap(item: &MemoryItem, raw_query: &str, ascii_terms: &[String], cjk_terms: &[String]) -> f64 {
    let (title_l, content_l, tags_l, raw_l) = (
        item.title.to_lowercase(), item.content.to_lowercase(),
        item.tags.join(" ").to_lowercase(), raw_query.to_lowercase(),
    );
    let exact_bonus = if raw_l.chars().count() < 2 { 0.0 }
        else if title_l.contains(&raw_l) { 0.45 }
        else if content_l.contains(&raw_l) { 0.30 }
        else { 0.0 };
    let total_terms = ascii_terms.len() + cjk_terms.len();
    if total_terms == 0 { return exact_bonus; }
    let (mut matched_weight, mut matched_count) = (0.0, 0usize);
    for term in ascii_terms.iter().chain(cjk_terms.iter()) {
        let w = if title_l.contains(term.as_str()) { 1.35 }
            else if tags_l.contains(term.as_str()) { 1.15 }
            else if content_l.contains(term.as_str()) { 1.0 }
            else { 0.0 };
        if w > 0.0 { matched_weight += w; matched_count += 1; }
    }
    if matched_count == 0 { return exact_bonus; }
    let coverage = (matched_weight / (total_terms.min(6) as f64).max(1.0)).min(1.0);
    let confidence_scale = if total_terms >= 4 && matched_count == 1 && exact_bonus == 0.0 { 0.55 } else { 1.0 };
    ((coverage * 0.85 * confidence_scale) + exact_bonus).min(1.0)
}

/// Deterministic, zero-dependency 128-dim L2-normalized local semantic embedding using
/// bilingual terms hashed with signed random projection (Feature Hashing / FNV-1a).
pub fn compute_local_semantic_embedding(text: &str) -> Vec<f32> {
    const DIMS: usize = 128;
    let mut vec = vec![0.0f32; DIMS];
    let mut add_feature = |feat: &str, weight: f32| {
        if feat.is_empty() { return; }
        let mut h: u64 = 0xcbf29ce484222325;
        for b in feat.as_bytes() { h = (h ^ *b as u64).wrapping_mul(0x100000001b3); }
        vec[(h as usize) % DIMS] += if ((h >> 8) & 1) == 0 { weight } else { -weight };
    };
    let (ascii_terms, cjk_terms) = extract_bilingual_terms(&text.to_lowercase());
    for term in ascii_terms.into_iter().chain(cjk_terms) {
        add_feature(&term, 1.5);
        if term.is_ascii() && term.len() >= 4 {
            for win in term.as_bytes().windows(3) {
                if let Ok(tri) = std::str::from_utf8(win) { add_feature(tri, 0.45); }
            }
        }
    }
    let norm = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
    if norm > 1e-6 { for v in &mut vec { *v /= norm; } }
    vec
}

fn encode_f32_vec_le(vec: &[f32]) -> Vec<u8> {
    vec.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn cosine_similarity_le_blob(query_norm: &[f32], blob: &[u8]) -> f32 {
    if blob.len() != query_norm.len() * 4 || query_norm.is_empty() { return 0.0; }
    let (mut dot, mut b_sq) = (0.0f32, 0.0f32);
    for (q, chunk) in query_norm.iter().zip(blob.chunks_exact(4)) {
        let b = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        dot += q * b;
        b_sq += b * b;
    }
    let denom = b_sq.sqrt();
    if denom <= 1e-6 { 0.0 } else { (dot / denom).clamp(-1.0, 1.0) }
}

pub const COMPACT_SETTING: &str = "assistant.auto_compact_trigger_percent";
pub const MOBILE_CHAT_SETTING: &str = "chat.preferences";

pub fn setting_storage_key(key: &str) -> &str {
    if key == MOBILE_CHAT_SETTING { COMPACT_SETTING } else { key }
}

/// Nola 2.0 shipped both the mobile chat preference object and the desktop
/// percentage. Read the original mobile record when no Core record exists.
/// Keep its bytes untouched and its revision when the user next saves.
pub fn read_setting_record(
    key: &str, mut read: impl FnMut(&str) -> Result<Option<Value>, StoreError>,
) -> Result<Option<Value>, StoreError> {
    let canonical = setting_storage_key(key);
    let current = read(&format!("product_setting:{canonical}"))?;
    if canonical != COMPACT_SETTING { return Ok(current); }
    let (raw, source) = match current {
        Some(raw) if key == canonical => return Ok(Some(raw)),
        Some(raw) => (raw, canonical),
        None => match read(&format!("product_setting:{MOBILE_CHAT_SETTING}"))? {
            Some(raw) => (raw, MOBILE_CHAT_SETTING),
            None => return Ok(None),
        }
    };
    if raw["__nola_setting"] == true && raw["deleted"] == true { return Ok(Some(raw)); }
    let stored = unwrap_product_setting_value(&raw)
        .ok_or_else(|| StoreError::Other("invalid stored auto-compaction preference".into()))?;
    let pct = compaction_setting_percent(source, stored).map_err(StoreError::Other)?;
    let value = if key == MOBILE_CHAT_SETTING {
        serde_json::json!({"schemaVersion":1, "autoCompactTriggerPercent":pct})
    } else { Value::from(pct) };
    Ok(Some(serde_json::json!({
        "__nola_setting":true,"key":key,"value":value,"value_json":value.to_string(),
        "revision":product_setting_revision(Some(&raw)), "updated_at_ms":raw["updated_at_ms"].as_i64().unwrap_or(0)
    })))
}

pub fn compaction_setting_percent(key: &str, value: &Value) -> Result<u8, String> {
    let percent = if key == MOBILE_CHAT_SETTING {
        if value["schemaVersion"] != 1 {
            return Err("unsupported chat preferences schema".into());
        }
        // The published mobile controls accepted up to 95%. The execution
        // budget always caps this at 92% to reserve room for output.
        value["autoCompactTriggerPercent"].as_u64()
            .filter(|p| (nola_types::AUTO_COMPACT_MIN_PERCENT as u64..=95).contains(p))
    } else {
        parse_setting_u64(unwrap_product_setting_value(value).unwrap_or(value), false)
    };
    percent.map(nola_types::effective_auto_compact_percent)
        .ok_or_else(|| "invalid auto-compaction percentage".into())
}

pub fn product_setting_revision(raw: Option<&Value>) -> u64 {
    match raw {
        Some(v) if v["__nola_setting"] == true => v["revision"].as_u64().unwrap_or(0),
        Some(_) => 1,
        None => 0,
    }
}

pub fn next_product_setting_revision(raw: Option<&Value>) -> Result<u64, StoreError> {
    product_setting_revision(raw).checked_add(1).filter(|r| *r <= i64::MAX as u64)
        .ok_or_else(|| StoreError::Conflict("setting revision exhausted".into()))
}

/// Unwrap a `product_setting:*` JSON value from either:
/// 1. Nola's canonical setting envelope (`{"__nola_setting": true, "deleted": false, "value": ...}`),
/// 2. `MacAssistantPreferences`'s versioned envelope (`{"schemaVersion": 1, "value": ...}` or
///    `{"schema_version": 1, "value": ...}`), including when nested inside a `__nola_setting` envelope, or
/// 3. Bare JSON primitives/objects written directly by Web/CLI.
///
/// Returns `None` if the setting is tombstoned (`"deleted": true`) or missing `"value"`.
pub fn unwrap_product_setting_value(raw: &Value) -> Option<&Value> {
    let mut inner = if raw.get("__nola_setting").and_then(Value::as_bool) == Some(true) {
        if raw.get("deleted").and_then(Value::as_bool) == Some(true) { return None; }
        raw.get("value")?
    } else { raw };
    if let Some(obj) = inner.as_object() {
        if (obj.contains_key("schemaVersion") || obj.contains_key("schema_version")) && obj.contains_key("value") {
            inner = obj.get("value")?;
        }
    }
    Some(inner)
}
