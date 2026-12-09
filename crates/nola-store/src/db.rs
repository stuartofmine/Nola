// SPDX-License-Identifier: Apache-2.0
//! SQLite WAL + FTS5 unified store with per-scope event retention,
//! atomic `VACUUM INTO` backup, and generic typed business-module CRUD.

mod session_history;
pub use session_history::HistoryBoundary;

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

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
        use nola_types::{CanonicalError, ErrorCategory, RecoveryAction};

        let (code, category, msg) = match err {
            StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => (
                "not_found",
                ErrorCategory::NotFound,
                "Requested record was not found.",
            ),
            StoreError::Sqlite(_) => (
                "storage_error",
                ErrorCategory::Storage,
                "A local database error occurred.",
            ),
            StoreError::Io(_) => (
                "storage_io_error",
                ErrorCategory::Storage,
                "A local storage I/O error occurred.",
            ),
            StoreError::Json(_) => (
                "storage_serialization_error",
                ErrorCategory::Storage,
                "Stored data could not be decoded.",
            ),
            StoreError::Crypto(_) => (
                "storage_crypto_error",
                ErrorCategory::Storage,
                "Local encrypted vault operation failed.",
            ),
            StoreError::LockBusy(_) => (
                "storage_lock_busy",
                ErrorCategory::Conflict,
                "Another Nola process is currently using the database. Please retry shortly.",
            ),
            StoreError::IncompatibleSchema(_) => (
                "incompatible_schema",
                ErrorCategory::Validation,
                "The database schema is incompatible with this version of Nola.",
            ),
            StoreError::Other(_) => (
                "storage_error",
                ErrorCategory::Storage,
                "A local storage error occurred.",
            ),
        };
        let out = CanonicalError::new(code, category, msg).with_debug_detail(err.to_string());
        match err {
            StoreError::LockBusy(_) => out
                .with_retryable(true)
                .with_recovery_action(RecoveryAction::WaitAndRetry),
            StoreError::IncompatibleSchema(_) => out.with_recovery_action(RecoveryAction::None),
            _ => out,
        }
    }
}

impl From<StoreError> for nola_types::CanonicalError {
    fn from(err: StoreError) -> Self {
        Self::from(&err)
    }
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

/// Paired journals contain copies of the conversation outside the message table. Use their
/// stored identities to identify runs, since conversation IDs may themselves contain colons.
fn delete_paired_journals(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<(), StoreError> {
    let mut runs = std::collections::BTreeSet::<String>::new();
    let mut request_digests = std::collections::BTreeSet::<String>::new();
    for (namespace, owner_path, run_path) in [
        (
            "remote_sub_server_receipt",
            "$.identity.conversation_id",
            "$.identity.submission_id",
        ),
        (
            "source_submission",
            "$.identity.conversation_id",
            "$.identity.submission_id",
        ),
        (
            "journal_head",
            "$.identity.conversation_id",
            "$.identity.run_id",
        ),
        (
            "run_admission_head",
            "$.identity.conversation_id",
            "$.identity.run_id",
        ),
        (
            "run_admissions",
            "$[0].identity.conversation_id",
            "$[0].identity.run_id",
        ),
        (
            "run_terminal_seal",
            "$.identity.conversation_id",
            "$.identity.run_id",
        ),
        ("received_admission", "$.identity.conversation_id", "$.identity.run_id"),
        ("received_journal", "$.identity.conversation_id", "$.identity.run_id"),
        ("committed_run", "$.conversation_id", "$.run_id"),
        ("run_terminal", "$.conversation_id", "$.run_id"),
    ] {
        let scope = match namespace {
            "remote_sub_server_receipt" | "journal_head" | "run_admission_head" | "run_admissions"
            | "run_terminal_seal" => format!("{namespace}:{id}"),
            _ => namespace.to_owned(),
        };
        let records = query_vec(
            tx,
            "SELECT key, json_extract(value_json,?4), json_extract(value_json,'$.identity.client_id'),
                    json_extract(value_json,'$.request_digest') FROM kv
             WHERE key >= ?1 AND key < ?2 AND json_extract(value_json,?3)=?5",
            params![format!("{scope}:"), format!("{scope};"), owner_path, run_path, id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?, row.get::<_, Option<String>>(3)?)),
        )?;
        for (key, run, client, digest) in records {
            tx.execute("DELETE FROM kv WHERE key=?1", [&key])?;
            if let Some(run) = run {
                runs.insert(run);
            }
            if let Some(client) = client {
                tx.execute(
                    "DELETE FROM kv WHERE key=?1",
                    [format!("paired_latest:{id}:{client}")],
                )?;
            }
            if namespace == "source_submission" {
                if let Some(digest) = digest {
                    request_digests.insert(digest);
                }
            }
        }
    }
    for namespace in ["received_run_owner", "received_message_owner", "received_journal_owner", "journal_stage"] {
        let prefix = format!("{namespace}:{id}");
        tx.execute("DELETE FROM kv WHERE key>=?1 AND key<?2", params![format!("{prefix}:"),format!("{prefix};")])?;
    }
    for run in runs {
        for namespace in [
            "source_submission_by_run",
            "journal_records",
            "run_terminal_manifest",
        ] {
            tx.execute(
                "DELETE FROM kv WHERE key=?1",
                [format!("{namespace}:{id}:{run}")],
            )?;
        }
        for namespace in [
            "assistant_journal_content",
            "assistant_journal_content_by_root",
        ] {
            let key = format!("{namespace}:{id}:{run}");
            tx.execute(
                "DELETE FROM kv WHERE key>=?1 AND key<?2",
                params![format!("{key}:"), format!("{key};")],
            )?;
        }
    }
    tx.execute(
        "DELETE FROM module_records WHERE kind IN ('assistant_journal_part','assistant_journal_record')
         AND COALESCE(json_extract(json,'$.identity.conversation_id'),json_extract(json,'$.header.identity.conversation_id'))=?1", [id],
    )?;
    for namespace in ["journal_heads_by_conv", "paired_worker", "active_run"] {
        tx.execute("DELETE FROM kv WHERE key=?1", [format!("{namespace}:{id}")])?;
    }
    for digest in request_digests {
        tx.execute(
            "DELETE FROM kv WHERE key=?1 AND NOT EXISTS (SELECT 1 FROM kv WHERE key >= 'source_submission:'
             AND key < 'source_submission;' AND json_extract(value_json,'$.request_digest')=?2)",
            params![format!("source_submission_req:{digest}"),digest],
        )?;
    }
    Ok(())
}

/// Returns the smallest valid UTF-8 string strictly greater than every string starting with
/// `prefix` (in SQLite `BINARY` / UTF-8 byte order), or `None` when `prefix` is empty or
/// consists solely of `char::MAX` (`\u{10FFFF}`).
fn next_prefix_upper_bound(prefix: &str) -> Option<String> {
    for (byte_idx, ch) in prefix.char_indices().rev() {
        let next = if ch == '\u{D7FF}' {
            Some('\u{E000}')
        } else if ch < char::MAX {
            char::from_u32(ch as u32 + 1)
        } else {
            None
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
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

fn temp_sibling_path(base: &Path, tag: &str) -> Result<std::path::PathBuf, StoreError> {
    let mut nonce = [0u8; 8];
    getrandom::getrandom(&mut nonce)
        .map_err(|e| StoreError::Other(format!("csprng failed: {e}")))?;
    let hex: String = nonce.iter().map(|b| format!("{b:02x}")).collect();
    Ok(std::path::PathBuf::from(format!("{}.{tag}.{hex}", base.display())))
}

fn remove_sqlite_sidecars(path: &Path) {
    let _ = std::fs::remove_file(format!("{}-wal", path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", path.display()));
}

fn read_pragma_u32(conn: &Connection, pragma: &str) -> Result<u32, StoreError> {
    Ok(conn.query_row(pragma, [], |r| Ok(r.get::<_, i64>(0)? as u32))?)
}

fn query_vec<T>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
    map: impl FnMut(&rusqlite::Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, StoreError> {
    let mut stmt = conn.prepare_cached(sql)?;
    let rows = stmt.query_map(params, map)?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

pub(crate) fn query_json_opt<T: DeserializeOwned>(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Option<T>, StoreError> {
    let mut stmt = conn.prepare_cached(sql)?;
    let raw: Option<String> = stmt.query_row(params, |r| r.get(0)).optional()?;
    raw.map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(StoreError::from)
}

pub(crate) fn upsert_kv_raw(
    conn: &Connection,
    key: &str,
    raw: &str,
    ts: i64,
) -> Result<(), StoreError> {
    let mut stmt = conn.prepare_cached(
        "INSERT INTO kv (key, value_json, updated_at_ms) VALUES (?1, ?2, ?3)
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_at_ms = excluded.updated_at_ms",
    )?;
    stmt.execute(params![key, raw, ts])?;
    Ok(())
}

fn upsert_kv_conn(conn: &Connection, key: &str, value: &Value) -> Result<(), StoreError> {
    let raw = serde_json::to_string(value)?;
    upsert_kv_raw(conn, key, &raw, now_ms())
}

fn upsert_module_record_conn<T: Serialize>(
    conn: &Connection,
    kind: &str,
    id: &str,
    record: &T,
) -> Result<(), StoreError> {
    let raw = serde_json::to_string(record)?;
    let mut stmt = conn.prepare_cached(
        "INSERT INTO module_records (kind, id, json, updated_at_ms) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(kind, id) DO UPDATE SET json = excluded.json, updated_at_ms = excluded.updated_at_ms",
    )?;
    stmt.execute(params![kind, id, raw, now_ms()])?;
    Ok(())
}

fn exec_affected(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<bool, StoreError> {
    let mut stmt = conn.prepare_cached(sql)?;
    Ok(stmt.execute(params)? > 0)
}

fn row_to_string_pair(r: &rusqlite::Row<'_>) -> rusqlite::Result<(String, String)> {
    Ok((r.get(0)?, r.get(1)?))
}

fn query_prefix_pairs(
    conn: &Connection,
    table: &str,
    key_col: &str,
    val_col: &str,
    prefix: &str,
    extra_eq: Option<(&str, &str)>,
) -> Result<Vec<(String, String)>, StoreError> {
    let mut vals: Vec<rusqlite::types::Value> = Vec::with_capacity(3);
    let mut conds = Vec::with_capacity(3);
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
    let sql = format!(
        "SELECT {key_col}, {val_col} FROM {table} WHERE {} ORDER BY {key_col} ASC",
        conds.join(" AND ")
    );
    query_vec(conn, &sql, params_from_iter(vals), row_to_string_pair)
}

fn delete_source_chunks_tx(tx: &rusqlite::Transaction<'_>, source_id: &str) -> Result<usize, StoreError> {
    let deleted = tx.execute("DELETE FROM doc_chunks WHERE source_id = ?1", params![source_id])?;
    tx.execute("DELETE FROM doc_chunks_fts WHERE source_id = ?1", params![source_id])?;
    Ok(deleted)
}

fn row_to_session(r: &rusqlite::Row<'_>) -> rusqlite::Result<Session> {
    Ok(Session {
        id: r.get(0)?,
        title: r.get(1)?,
        workspace_root: r.get(2)?,
        model_connection: r.get(3)?,
        model_id: r.get(4)?,
        created_at_ms: r.get(5)?,
        updated_at_ms: r.get(6)?,
    })
}

fn query_events(
    conn: &Connection,
    sql: &str,
    params: impl rusqlite::Params,
) -> Result<Vec<StoredEvent>, StoreError> {
    let raw_rows = query_vec(conn, sql, params, |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })?;
    let mut out = Vec::with_capacity(raw_rows.len());
    for (scope, seq, kind, raw, created_at_ms) in raw_rows {
        out.push(StoredEvent {
            scope,
            seq,
            kind,
            payload: serde_json::from_str(&raw)?,
            created_at_ms,
        });
    }
    Ok(out)
}

fn row_to_memory_item(r: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryItem> {
    let tags_raw: String = r.get(4)?;
    Ok(MemoryItem {
        id: r.get(0)?,
        namespace: r.get(1)?,
        title: r.get(2)?,
        content: r.get(3)?,
        tags: serde_json::from_str(&tags_raw).unwrap_or_default(),
        created_at_ms: r.get(5)?,
        updated_at_ms: r.get(6)?,
    })
}

fn row_to_doc_chunk_hit(r: &rusqlite::Row<'_>, with_score: bool) -> rusqlite::Result<DocChunkHit> {
    Ok(DocChunkHit {
        id: r.get(0)?,
        source_id: r.get(1)?,
        path: r.get(2)?,
        chunk_index: r.get(3)?,
        content: r.get(4)?,
        sha256: r.get(5)?,
        updated_at_ms: r.get(6)?,
        score: if with_score { r.get(7)? } else { 0.0 },
    })
}

fn row_to_code_symbol(r: &rusqlite::Row<'_>) -> rusqlite::Result<CodeSymbolRow> {
    Ok(CodeSymbolRow {
        id: r.get(0)?,
        workspace_root: r.get(1)?,
        rel_path: r.get(2)?,
        name: r.get(3)?,
        qualified_name: r.get(4)?,
        kind: r.get(5)?,
        language: r.get(6)?,
        start_line: r.get(7)?,
        end_line: r.get(8)?,
        signature: r.get(9)?,
    })
}

fn row_to_code_edge(r: &rusqlite::Row<'_>) -> rusqlite::Result<CodeEdgeRow> {
    Ok(CodeEdgeRow {
        workspace_root: r.get(0)?,
        from_symbol: r.get(1)?,
        to_symbol: r.get(2)?,
        rel_path: r.get(3)?,
        line: r.get(4)?,
        edge_kind: r.get(5)?,
    })
}

fn decode_module_records<T: DeserializeOwned>(kind: &str, rows: Vec<(String, String)>) -> Vec<T> {
    let mut out = Vec::with_capacity(rows.len());
    for (id, raw) in rows {
        match serde_json::from_str::<T>(&raw) {
            Ok(rec) => out.push(rec),
            Err(e) => {
                eprintln!(
                    "nola-store: skipping incompatible module_record kind='{kind}' id='{id}': {e}"
                );
            }
        }
    }
    out
}

fn insert_event_with_watermark_tx(
    tx: &rusqlite::Transaction<'_>,
    scope: &str,
    kind: &str,
    payload_json: &str,
    searchable_text: Option<&str>,
    ts: i64,
    cap: i64,
    prune_fts: bool,
) -> Result<i64, StoreError> {
    let current_max: i64 = tx
        .query_row(
            "SELECT max_seq FROM event_watermarks WHERE scope = ?1",
            params![scope],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let next_seq = current_max + 1;
    tx.execute(
        "INSERT INTO events (scope, seq, kind, payload_json, created_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![scope, next_seq, kind, payload_json, ts],
    )?;
    if let Some(text) = searchable_text.filter(|t| !t.is_empty()) {
        tx.execute(
            "INSERT INTO events_fts (scope_id, seq, kind, text)
             VALUES (?1, ?2, ?3, ?4)",
            params![scope, next_seq, kind, text],
        )?;
    }
    // Per-scope pruning: NEVER evicts events belonging to any other scope!
    let cutoff_seq = next_seq.saturating_sub(cap);
    if cutoff_seq > 0 {
        tx.execute(
            "DELETE FROM events WHERE scope = ?1 AND seq <= ?2",
            params![scope, cutoff_seq],
        )?;
        if prune_fts {
            tx.execute(
                "DELETE FROM events_fts WHERE scope_id = ?1 AND CAST(seq AS INTEGER) <= ?2",
                params![scope, cutoff_seq],
            )?;
        }
    }
    let min_retained = (cutoff_seq + 1).max(1);
    tx.execute(
        "INSERT INTO event_watermarks (scope, min_retained_seq, max_seq)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(scope) DO UPDATE SET
           min_retained_seq = MAX(event_watermarks.min_retained_seq, excluded.min_retained_seq),
           max_seq = excluded.max_seq",
        params![scope, min_retained, next_seq],
    )?;
    Ok(next_seq)
}

fn delete_code_file_index_rows_tx(
    tx: &rusqlite::Transaction<'_>,
    workspace_root: &str,
    rel_path: &str,
) -> Result<(), StoreError> {
    tx.execute(
        "DELETE FROM code_symbols_fts
         WHERE id IN (
             SELECT id FROM code_symbols WHERE workspace_root = ?1 AND rel_path = ?2
         )",
        params![workspace_root, rel_path],
    )?;
    tx.execute(
        "DELETE FROM code_symbols WHERE workspace_root = ?1 AND rel_path = ?2",
        params![workspace_root, rel_path],
    )?;
    tx.execute(
        "DELETE FROM code_edges WHERE workspace_root = ?1 AND rel_path = ?2",
        params![workspace_root, rel_path],
    )?;
    Ok(())
}

fn read_mcp_rows(conn: &rusqlite::Connection) -> Result<Vec<(McpServerConfig, i64)>, StoreError> {
    let mut stmt = conn.prepare("SELECT json, updated_at_ms FROM mcp_servers ORDER BY id")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    rows.map(|row| {
        let (raw, revision) = row?;
        Ok((serde_json::from_str(&raw)?, revision))
    })
    .collect()
}

impl StoreTx<'_> {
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

    pub fn append_event(
        &self,
        scope: &str,
        kind: &str,
        payload: Value,
        max_events_per_scope: i64,
    ) -> Result<SessionEvent, StoreError> {
        let tx = self.tx;
        let payload_json = serde_json::to_string(&payload)?;
        let searchable_text = extract_searchable_event_text(&payload);
        let ts = now_ms();
        let next_seq = insert_event_with_watermark_tx(
            tx,
            scope,
            kind,
            &payload_json,
            Some(&searchable_text),
            ts,
            max_events_per_scope.max(1),
            true,
        )?;
        let updated_sessions = tx.execute(
            "UPDATE sessions SET updated_at_ms = ?1 WHERE id = ?2",
            params![ts, scope],
        )?;
        if updated_sessions > 0 && !scope.starts_with("__proj__:") {
            Store::bump_conversations_projection_tx(tx, "session_event", scope, ts)?;
        }
        Ok(SessionEvent {
            scope: scope.to_string(),
            seq: next_seq,
            kind: kind.to_string(),
            payload,
            created_at_ms: ts,
        })
    }

    pub fn list_mcp_servers_with_revisions(
        &self,
    ) -> Result<Vec<(McpServerConfig, i64)>, StoreError> {
        read_mcp_rows(self.tx)
    }

    pub fn upsert_mcp_server(&self, cfg: &McpServerConfig) -> Result<(), StoreError> {
        self.tx.execute(
            "INSERT INTO mcp_servers (id, json, updated_at_ms) VALUES (?1, ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET json=excluded.json,
             updated_at_ms=MAX(mcp_servers.updated_at_ms+1, excluded.updated_at_ms)",
            params![cfg.id, serde_json::to_string(cfg)?, now_ms()],
        )?;
        Ok(())
    }

    pub fn delete_mcp_server(&self, id: &str) -> Result<bool, StoreError> {
        exec_affected(self.tx, "DELETE FROM mcp_servers WHERE id=?1", [id])
    }

    pub fn set_kv(&self, key: &str, value: &Value) -> Result<(), StoreError> {
        upsert_kv_conn(self.tx, key, value)
    }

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

    pub fn list_module_record_ids(&self, kind: &str) -> Result<Vec<String>, StoreError> {
        let mut stmt = self.tx.prepare_cached("SELECT id FROM module_records WHERE kind = ?1")?;
        let rows = stmt.query_map(params![kind], |row| row.get(0))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn get_module_record<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<Option<T>, StoreError> {
        query_json_opt(
            self.tx,
            "SELECT json FROM module_records WHERE kind=?1 AND id=?2",
            params![kind, id],
        )
    }

    pub fn put_module_record<T: Serialize>(
        &self,
        kind: &str,
        id: &str,
        record: &T,
    ) -> Result<(), StoreError> {
        if kind == "durable_task" {
            let value = serde_json::to_value(record)?;
            for field in ["parent_session_id", "session_id", "child_session_id"] {
                if let Some(owner) = value[field].as_str() {
                    if self.get_kv(&format!("conversation_tombstone:{owner}"))?.is_some() {
                        return Err(StoreError::Other("Task conversation was deleted".into()));
                    }
                }
            }
        }
        upsert_module_record_conn(self.tx, kind, id, record)
    }

    pub fn delete_module_record(&self, kind: &str, id: &str) -> Result<bool, StoreError> {
        exec_affected(
            self.tx,
            "DELETE FROM module_records WHERE kind = ?1 AND id = ?2",
            params![kind, id],
        )
    }
}

/// Thread-safe handle to Nola v2's SQLite WAL store.
#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
    poisoned: Arc<AtomicBool>,
}

impl Store {
    /// Open or create a persistent SQLite WAL database at `path`.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        ensure_parent_dir(path)?;
        let conn = Connection::open(path)?;
        Self::init(conn)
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
        conn.execute_batch("PRAGMA busy_timeout = 5000;")?;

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
        if app_id == 0 {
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
        let schema_batch = format!(
            "PRAGMA busy_timeout = 5000;
             PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA foreign_keys = ON;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -16000;
             PRAGMA mmap_size = 67108864;
             BEGIN IMMEDIATE;
             PRAGMA application_id = {NOLA_SQLITE_APPLICATION_ID};
             PRAGMA user_version = {NOLA_SQLITE_USER_VERSION};

             CREATE TABLE IF NOT EXISTS sessions (
                 id TEXT PRIMARY KEY,
                 title TEXT NOT NULL,
                 workspace_root TEXT NOT NULL,
                 model_connection TEXT,
                 model_id TEXT,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_sessions_updated_at
                 ON sessions (updated_at_ms DESC, id);

             CREATE TABLE IF NOT EXISTS events (
                 scope TEXT NOT NULL,
                 seq INTEGER NOT NULL,
                 kind TEXT NOT NULL,
                 payload_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 PRIMARY KEY (scope, seq)
             );

             CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(
                 scope_id UNINDEXED,
                 seq UNINDEXED,
                 kind UNINDEXED,
                 text,
                 tokenize='unicode61'
             );

             CREATE TABLE IF NOT EXISTS event_watermarks (
                 scope TEXT PRIMARY KEY,
                 min_retained_seq INTEGER NOT NULL,
                 max_seq INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS memory_items (
                 id TEXT PRIMARY KEY,
                 namespace TEXT NOT NULL,
                 title TEXT NOT NULL,
                 content TEXT NOT NULL,
                 tags_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_memory_items_ns_updated
                 ON memory_items (namespace, updated_at_ms DESC);

             CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(
                 id UNINDEXED,
                 namespace,
                 title,
                 content,
                 tags
             );

             CREATE TABLE IF NOT EXISTS kv (
                 key TEXT PRIMARY KEY,
                 value_json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS mcp_servers (
                 id TEXT PRIMARY KEY,
                 json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS module_records (
                 kind TEXT NOT NULL,
                 id TEXT NOT NULL,
                 json TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 PRIMARY KEY (kind, id)
             );
             CREATE INDEX IF NOT EXISTS idx_module_records_kind_updated
                 ON module_records (kind, updated_at_ms DESC);

             CREATE TABLE IF NOT EXISTS sync_changes (
                 id TEXT PRIMARY KEY,
                 scope TEXT NOT NULL,
                 entity_kind TEXT NOT NULL,
                 entity_id TEXT NOT NULL,
                 payload_json TEXT NOT NULL,
                 created_at_ms INTEGER NOT NULL,
                 resolved INTEGER NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS idx_sync_changes_pending
                 ON sync_changes (resolved, created_at_ms ASC);

             CREATE TABLE IF NOT EXISTS sync_cursors (
                 peer_id TEXT PRIMARY KEY,
                 cursor TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS doc_chunks (
                 id TEXT PRIMARY KEY,
                 source_id TEXT NOT NULL,
                 path TEXT NOT NULL,
                 chunk_index INTEGER NOT NULL,
                 content TEXT NOT NULL,
                 sha256 TEXT NOT NULL,
                 updated_at_ms INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_doc_chunks_source
                 ON doc_chunks (source_id, path, chunk_index);

             CREATE VIRTUAL TABLE IF NOT EXISTS doc_chunks_fts USING fts5(
                 id UNINDEXED,
                 source_id UNINDEXED,
                 path,
                 content,
                 tokenize='unicode61'
             );

             CREATE TABLE IF NOT EXISTS code_files (
                 workspace_root TEXT NOT NULL,
                 rel_path TEXT NOT NULL,
                 sha256 TEXT NOT NULL,
                 language TEXT NOT NULL,
                 line_count INTEGER NOT NULL,
                 updated_at_ms INTEGER NOT NULL,
                 PRIMARY KEY (workspace_root, rel_path)
             );

             CREATE TABLE IF NOT EXISTS code_symbols (
                 id TEXT PRIMARY KEY,
                 workspace_root TEXT NOT NULL,
                 rel_path TEXT NOT NULL,
                 name TEXT NOT NULL,
                 qualified_name TEXT NOT NULL,
                 kind TEXT NOT NULL,
                 language TEXT NOT NULL,
                 start_line INTEGER NOT NULL,
                 end_line INTEGER NOT NULL,
                 signature TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_code_symbols_ws_file
                 ON code_symbols (workspace_root, rel_path);

             CREATE VIRTUAL TABLE IF NOT EXISTS code_symbols_fts USING fts5(
                 id UNINDEXED,
                 workspace_root UNINDEXED,
                 rel_path,
                 name,
                 qualified_name,
                 signature,
                 tokenize='unicode61'
             );

             CREATE TABLE IF NOT EXISTS code_edges (
                 workspace_root TEXT NOT NULL,
                 from_symbol TEXT NOT NULL,
                 to_symbol TEXT NOT NULL,
                 rel_path TEXT NOT NULL,
                 line INTEGER NOT NULL,
                 edge_kind TEXT NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_code_edges_from
                 ON code_edges (workspace_root, from_symbol);
             CREATE INDEX IF NOT EXISTS idx_code_edges_to
                 ON code_edges (workspace_root, to_symbol);
             CREATE INDEX IF NOT EXISTS idx_code_edges_file
                 ON code_edges (workspace_root, rel_path);
             COMMIT;"
        );
        conn.execute_batch(&schema_batch)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            poisoned: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Returns true if a previous transaction commit failed and fenced this store read-only.
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::SeqCst)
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
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| StoreError::Other("store mutex poisoned".into()))?;
        f(&mut guard)
    }

    fn with_write_conn<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.check_write_fence()?;
        self.with_conn(f)
    }

    fn run_write_tx<T>(
        &self,
        f: impl FnOnce(&rusqlite::Transaction<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.check_write_fence()?;
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let out = f(&tx)?;
            if let Err(e) = tx.commit() {
                let is_transient_lock = matches!(
                    e,
                    rusqlite::Error::SqliteFailure(ffi_err, _)
                        if matches!(
                            ffi_err.code,
                            rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                        )
                );
                if !is_transient_lock {
                    self.poison_connection(conn);
                }
                return Err(StoreError::Sqlite(e));
            }
            Ok(out)
        })
    }

    /// Look up related KV records against a single SQLite read snapshot.
    pub fn with_kv_snapshot<T>(
        &self,
        read: impl FnOnce(&dyn Fn(&str) -> Result<Option<Value>, StoreError>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let snapshot = StoreTx { tx: &tx };
            let value = read(&|key| snapshot.get_kv(key))?;
            tx.commit()?;
            Ok(value)
        })
    }

    /// Execute multiple KV and module-record mutations inside a single atomic
    /// `BEGIN IMMEDIATE ... COMMIT` SQLite transaction so callers incur at most
    /// one WAL flush/fsync per logical commit instead of one per statement.
    pub fn with_write_tx<T>(
        &self,
        f: impl FnOnce(&StoreTx<'_>) -> Result<T, StoreError>,
    ) -> Result<T, StoreError> {
        self.run_write_tx(|tx| {
            let handle = StoreTx { tx };
            f(&handle)
        })
    }

    // --- Sessions ---

    fn bump_conversations_projection_tx(
        tx: &rusqlite::Transaction<'_>,
        mutation_type: &str,
        session_id: &str,
        ts: i64,
    ) -> Result<(), StoreError> {
        let payload_json = serde_json::json!({
            "conversation_id": session_id,
            "mutation": {
                "type": mutation_type,
                "conversation_id": session_id,
                "updated_at_ms": ts
            }
        })
        .to_string();
        insert_event_with_watermark_tx(
            tx,
            CONVERSATIONS_PROJECTION_SCOPE,
            "projection",
            &payload_json,
            None,
            ts,
            CONVERSATIONS_PROJECTION_CAP,
            false,
        )?;
        Ok(())
    }

    pub fn upsert_session(&self, session: &Session) -> Result<(), StoreError> {
        let ts = now_ms();
        self.run_write_tx(|tx| {
            tx.execute(
                "INSERT INTO sessions (id, title, workspace_root, model_connection, model_id, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                   title = excluded.title,
                   workspace_root = excluded.workspace_root,
                   model_connection = excluded.model_connection,
                   model_id = excluded.model_id,
                   updated_at_ms = excluded.updated_at_ms",
                params![
                    session.id,
                    session.title,
                    session.workspace_root,
                    session.model_connection,
                    session.model_id,
                    session.created_at_ms,
                    session.updated_at_ms,
                ],
            )?;
            Self::bump_conversations_projection_tx(tx, "session_upserted", &session.id, ts)?;
            Ok(())
        })
    }

    pub fn get_session(&self, id: &str) -> Result<Option<Session>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, title, workspace_root, model_connection, model_id, created_at_ms, updated_at_ms
                     FROM sessions WHERE id = ?1",
                    params![id],
                    row_to_session,
                )
                .optional()?)
        })
    }

    pub fn list_sessions(&self, limit: usize) -> Result<Vec<Session>, StoreError> {
        self.list_session_rows(limit, false)
    }

    /// Directory and resume views exclude owned expert conversations before applying their page limit.
    pub fn list_root_sessions(&self, limit: usize) -> Result<Vec<Session>, StoreError> {
        self.list_session_rows(limit, true)
    }

    fn list_session_rows(&self, limit: usize, roots_only: bool) -> Result<Vec<Session>, StoreError> {
        self.with_conn(|conn| {
            query_vec(
                conn,
                "SELECT id, title, workspace_root, model_connection, model_id, created_at_ms, updated_at_ms
                 FROM sessions
                 WHERE NOT ?2 OR (
                    NOT EXISTS (SELECT 1 FROM kv WHERE key = 'conversation_access_parent:' || sessions.id)
                    AND NOT EXISTS (
                        SELECT 1 FROM module_records
                        WHERE kind='durable_task' AND id=substr(sessions.id,5)
                          AND json_extract(json,'$.session_id')=sessions.id
                          AND length(json_extract(json,'$.parent_session_id'))>0
                    )
                 )
                 ORDER BY updated_at_ms DESC, id LIMIT ?1",
                params![limit.max(1) as i64, roots_only],
                row_to_session,
            )
        })
    }

    pub fn delete_session(&self, id: &str) -> Result<(), StoreError> {
        self.delete_session_tree(id).map(|_| ())
    }

    /// Collect ownership and remove the entire tree under the same SQLite write lock.
    pub fn delete_session_tree(&self, id: &str) -> Result<Vec<String>, StoreError> {
        self.run_write_tx(|tx| {
            let mut children = HashMap::<String, Vec<String>>::new();
            let mut links = tx.prepare(
                "SELECT json_extract(json,'$.parent_session_id'),
                        COALESCE(json_extract(json,'$.session_id'),json_extract(json,'$.child_session_id'))
                 FROM module_records WHERE kind='durable_task'
                 UNION ALL SELECT json_extract(value_json,'$'), substr(key,length('conversation_access_parent:')+1)
                 FROM kv WHERE key GLOB 'conversation_access_parent:*'"
            )?;
            for row in links.query_map([], |r| Ok((r.get::<_,Option<String>>(0)?, r.get::<_,Option<String>>(1)?)))? {
                if let (Some(parent), Some(child)) = row? {
                    if !child.is_empty() { children.entry(parent).or_default().push(child); }
                }
            }
            drop(links);
            let mut queue = vec![id.to_owned()];
            let mut seen = HashSet::new();
            let mut deleted = Vec::new();
            while let Some(owner) = queue.pop() {
                if !seen.insert(owner.clone()) { continue; }
                queue.extend(children.remove(&owner).unwrap_or_default());
                tx.execute("DELETE FROM module_records WHERE kind='durable_task' AND json_extract(json,'$.parent_session_id')=?1", [&owner])?;
                Self::delete_session_tx(tx, &owner)?;
                deleted.push(owner);
            }
            Ok(deleted)
        })
    }

    fn delete_session_tx(tx: &rusqlite::Transaction<'_>, id: &str) -> Result<(), StoreError> {
        let proj_scope = format!("__proj__:{id}");
        let exact_run_prefix = format!("exact_run_invocation:{id}:");
        let exact_run_upper = format!("{exact_run_prefix}\u{10FFFF}");
        let msg_admission_prefix = format!("msg_admission:{id}:");
        let msg_admission_upper = format!("{msg_admission_prefix}\u{10FFFF}");
        let kv_keys: Vec<String> = [
            "session_state:",
            "todos:",
            "plan:",
            "product_setting:web_host_chat_session/",
            "current_run:",
            "prepared_in_place_resend:",
            "prepared_edited_resend:",
            "session_draft:",
            "session_meta:",
            "plan_mode:",
            "conv_perm:",
            "conv_settings:",
        ]
        .iter()
        .map(|prefix| format!("{prefix}{id}"))
        .collect();
        let ts = now_ms();
        let deleted = tx.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
        // New conversations may have a draft before their first persisted message.
        // Record explicit deletion so a delayed control patch cannot revive that draft.
        StoreTx { tx }.set_kv(&format!("conversation_tombstone:{id}"), &Value::from(ts))?;
        StoreTx { tx }.clear_conversation_goal(id)?;
        delete_paired_journals(tx, id)?;
        for sql in [
            "DELETE FROM events WHERE scope IN (?1, ?2)",
            "DELETE FROM events_fts WHERE scope_id IN (?1, ?2)",
            "DELETE FROM event_watermarks WHERE scope IN (?1, ?2)",
        ] {
            tx.execute(sql, params![id, proj_scope])?;
        }
        tx.execute(
            "DELETE FROM kv WHERE key IN (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params_from_iter(kv_keys.iter()),
        )?;
        tx.execute(
            "DELETE FROM kv WHERE ((key >= ?1 AND key < ?2) OR (key >= ?3 AND key < ?4))
             AND (json_extract(value_json, '$.conversation_id')=?5
               OR (json_extract(value_json, '$.conversation_id') IS NULL AND
                   instr(substr(key,1+CASE WHEN key>=?1 AND key<?2 THEN length(?1) ELSE length(?3) END), ':')=0))",
            params![
                exact_run_prefix,
                exact_run_upper,
                msg_admission_prefix,
                msg_admission_upper,
                id
            ],
        )?;
        if deleted > 0 {
            Self::bump_conversations_projection_tx(tx, "session_deleted", id, ts)?;
        }
        Ok(())
    }

    // --- Per-Scope Append-Only Events with Isolated Retention ---

    pub fn append_event(
        &self,
        scope: &str,
        kind: &str,
        payload: Value,
        max_events_per_scope: i64,
    ) -> Result<SessionEvent, StoreError> {
        self.with_write_tx(|tx| tx.append_event(scope, kind, payload, max_events_per_scope))
    }

    /// Full-text search across conversation transcript events (`events_fts`) with BM25 ranking,
    /// capped token expression depth, and CJK / non-ASCII `LIKE` fallback.
    pub fn search_events_fts(
        &self,
        scope_id: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, StoreError> {
        let trimmed = sanitize_search_query(query);
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let lim = limit.max(1) as i64;
        self.with_conn(|conn| {
            run_fts_with_like_fallback(
                conn,
                &trimmed,
                false,
                |c, fts_query| {
                    query_events(
                        c,
                        "SELECT e.scope, e.seq, e.kind, e.payload_json, e.created_at_ms
                         FROM events_fts f
                         JOIN events e ON e.scope = f.scope_id AND e.seq = CAST(f.seq AS INTEGER)
                         WHERE events_fts MATCH ?1
                           AND (?2 IS NULL OR e.scope = ?2)
                         ORDER BY bm25(events_fts) ASC, e.created_at_ms DESC, e.seq DESC
                         LIMIT ?3",
                        params![fts_query, scope_id, lim],
                    )
                },
                |c, like_pat| {
                    query_events(
                        c,
                        "SELECT e.scope, e.seq, e.kind, e.payload_json, e.created_at_ms
                         FROM events_fts f
                         JOIN events e ON e.scope = f.scope_id AND e.seq = CAST(f.seq AS INTEGER)
                         WHERE (?1 IS NULL OR e.scope = ?1)
                           AND f.text LIKE ?2 ESCAPE '\\'
                         ORDER BY e.created_at_ms DESC, e.seq DESC
                         LIMIT ?3",
                        params![scope_id, like_pat, lim],
                    )
                },
            )
        })
    }

    /// Read an ordered slice of transcript events starting at `from_seq` (inclusive).
    pub fn read_event_range(
        &self,
        scope_id: &str,
        from_seq: i64,
        limit: usize,
    ) -> Result<Vec<StoredEvent>, StoreError> {
        self.with_conn(|conn| {
            query_events(
                conn,
                "SELECT scope, seq, kind, payload_json, created_at_ms
                 FROM events
                 WHERE scope = ?1 AND seq >= ?2
                 ORDER BY seq ASC
                 LIMIT ?3",
                params![scope_id, from_seq, limit.max(1) as i64],
            )
        })
    }

    pub fn latest_event_sequence(&self, scope: &str) -> Result<i64, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT max_seq FROM event_watermarks WHERE scope=?1",
                    [scope],
                    |row| row.get(0),
                )
                .optional()?
                .unwrap_or(0))
        })
    }

    pub fn events_after(
        &self,
        scope: &str,
        after_seq: i64,
        limit: usize,
    ) -> Result<EventPage, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Deferred)?;
            let watermark: Option<(i64, i64)> = tx
                .query_row(
                    "SELECT min_retained_seq, max_seq FROM event_watermarks WHERE scope = ?1",
                    params![scope],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let Some((min_retained, max_seq)) = watermark else {
                return Ok(EventPage::Events(Vec::new()));
            };
            if after_seq > 0 && after_seq.saturating_add(1) < min_retained {
                return Ok(EventPage::ResyncRequired {
                    earliest_retained_seq: min_retained,
                    latest_seq: max_seq,
                });
            }
            let out = query_events(
                &tx,
                "SELECT scope, seq, kind, payload_json, created_at_ms
                 FROM events
                 WHERE scope = ?1 AND seq > ?2
                 ORDER BY seq ASC
                 LIMIT ?3",
                params![scope, after_seq, limit.max(1) as i64],
            )?;
            Ok(EventPage::Events(out))
        })
    }

    // --- FTS5 Long-Term Memory ---

    pub fn memory_by_id(&self, id: &str) -> Result<Option<MemoryItem>, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .query_row(
                    "SELECT id, namespace, title, content, tags_json, created_at_ms, updated_at_ms
                     FROM memory_items WHERE id = ?1",
                    [id],
                    row_to_memory_item,
                )
                .optional()?)
        })
    }

    pub fn upsert_memory(&self, item: &MemoryItem) -> Result<(), StoreError> {
        self.write_memory(item, None).map(|_| ())
    }

    pub fn revise_memory(&self, item: &MemoryItem, expected_updated_at_ms: i64) -> Result<bool, StoreError> {
        self.write_memory(item, Some(expected_updated_at_ms))
    }

    fn write_memory(&self, item: &MemoryItem, expected_updated_at_ms: Option<i64>) -> Result<bool, StoreError> {
        let tags_json = serde_json::to_string(&item.tags)?;
        let tags_text = item.tags.join(" ");
        self.run_write_tx(|tx| {
            if let Some(revision) = expected_updated_at_ms {
                let matches: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM memory_items WHERE id = ?1 AND updated_at_ms = ?2)",
                    params![item.id, revision], |row| row.get(0),
                )?;
                if !matches {
                    return Ok(false);
                }
            }
            tx.execute(
                "INSERT INTO memory_items (id, namespace, title, content, tags_json, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                   namespace = excluded.namespace,
                   title = excluded.title,
                   content = excluded.content,
                   tags_json = excluded.tags_json,
                   updated_at_ms = excluded.updated_at_ms",
                params![
                    item.id,
                    item.namespace,
                    item.title,
                    item.content,
                    tags_json,
                    item.created_at_ms,
                    item.updated_at_ms,
                ],
            )?;
            tx.execute("DELETE FROM memory_fts WHERE id = ?1", params![item.id])?;
            tx.execute(
                "INSERT INTO memory_fts (id, namespace, title, content, tags)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![item.id, item.namespace, item.title, item.content, tags_text],
            )?;
            Ok(true)
        })
    }

    pub fn search_memory(
        &self,
        query: &str,
        namespace: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, StoreError> {
        let namespaces = namespace.map(|ns| [ns]);
        let scored = self.search_memory_scored(
            query,
            namespaces.as_ref().map(|a| a.as_slice()),
            limit,
        )?;
        Ok(scored.into_iter().map(|(item, _)| item).collect())
    }

    /// Hybrid bilingual (CJK 2-gram + ASCII prefix/FTS5 BM25) memory search returning
    /// `(MemoryItem, normalized_relevance_score)` where `score` is in `(0.0, 1.0]`.
    ///
    /// - Empty query returns the most recent items with score `1.0`.
    /// - Combines SQLite FTS5 BM25 (with prefix matching on alphanumeric words) and CJK
    ///   character bigram/substring recall + weighted field overlap (`title` > `tags` > `content`),
    ///   fixing the unicode61 blind spot on Chinese/Japanese/Korean queries.
    pub fn search_memory_scored(
        &self,
        query: &str,
        namespaces: Option<&[&str]>,
        limit: usize,
    ) -> Result<Vec<(MemoryItem, f64)>, StoreError> {
        let trimmed = sanitize_search_query(query);
        let cap = limit.max(1);
        self.with_conn(|conn| {
            if trimmed.is_empty() {
                let items = Self::list_memory_for_namespaces(conn, namespaces, cap)?;
                return Ok(items.into_iter().map(|m| (m, 1.0)).collect());
            }

            // Literal path/escape queries (e.g. Windows paths or escaped LIKE literals without spaces)
            // must match verbatim via escaped LIKE so `a\fooXbar` never falsely matches `a\foo%bar`.
            if !trimmed.contains(char::is_whitespace) && trimmed.contains('\\') {
                let (ns_clause, _, params_vec) =
                    build_filtered_text_params(escape_like_pattern(&trimmed), "namespace", namespaces, None);
                let sql = format!(
                    "SELECT id, namespace, title, content, tags_json, created_at_ms, updated_at_ms
                     FROM memory_items
                     WHERE (title LIKE ?1 ESCAPE '\\' OR content LIKE ?1 ESCAPE '\\' OR tags_json LIKE ?1 ESCAPE '\\'){ns_clause}
                     ORDER BY updated_at_ms DESC
                     LIMIT {cap}"
                );
                let items = query_vec(conn, &sql, params_from_iter(params_vec.iter()), row_to_memory_item)?;
                return Ok(items.into_iter().map(|m| (m, 1.0)).collect());
            }

            let (ascii_terms, cjk_terms) = extract_bilingual_terms(&trimmed);
            if ascii_terms.is_empty() && cjk_terms.is_empty() {
                let items = Self::list_memory_for_namespaces(conn, namespaces, cap)?;
                return Ok(items.into_iter().map(|m| (m, 0.5)).collect());
            }

            let candidate_cap = cap.saturating_mul(4).clamp(24, 160);
            let mut by_id: HashMap<String, (MemoryItem, f64)> = HashMap::new();

            // Channel A: SQLite FTS5 BM25 with prefix matching on word tokens.
            if let Some(fts_query) = build_bilingual_fts_query(&trimmed, &ascii_terms) {
                let (ns_clause, _, params_vec) =
                    build_filtered_text_params(fts_query, "namespace", namespaces, None);
                let sql = format!(
                    "SELECT m.id, m.namespace, m.title, m.content, m.tags_json, m.created_at_ms, m.updated_at_ms, bm25(memory_fts)
                     FROM memory_fts f
                     JOIN memory_items m ON m.id = f.id
                     WHERE memory_fts MATCH ?1{ns_clause}
                     ORDER BY bm25(memory_fts) ASC, m.updated_at_ms DESC
                     LIMIT {candidate_cap}"
                );
                if let Ok(mut stmt) = conn.prepare(&sql) {
                    if let Ok(rows) = stmt.query_map(params_from_iter(params_vec.iter()), |r| {
                        Ok((row_to_memory_item(r)?, r.get::<_, f64>(7).unwrap_or(-0.5)))
                    }) {
                        for (item, bm25_raw) in rows.flatten() {
                            by_id.insert(item.id.clone(), (item, bm25_to_normalized_score(bm25_raw)));
                        }
                    }
                }
            }

            // Channel B: CJK bigram + substring candidate recall (essential for Chinese/Japanese/Korean
            // where unicode61 cannot segment unspaced text, and helpful for compound identifiers).
            let mut probe_terms: Vec<&str> = cjk_terms.iter().take(16).map(String::as_str).collect();
            if by_id.len() < cap {
                for t in &ascii_terms {
                    if probe_terms.len() < 16 && t.len() >= 3 {
                        probe_terms.push(t.as_str());
                    }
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
                let (ns_clause, ns_params) =
                    build_in_filter_sql("namespace", namespaces, params_vec.len() + 1);
                params_vec.extend(ns_params);
                let sql = format!(
                    "SELECT id, namespace, title, content, tags_json, created_at_ms, updated_at_ms
                     FROM memory_items
                     WHERE ({}){ns_clause}
                     ORDER BY updated_at_ms DESC
                     LIMIT {candidate_cap}",
                    like_clauses.join(" OR ")
                );
                if let Ok(mut stmt) = conn.prepare(&sql) {
                    if let Ok(rows) =
                        stmt.query_map(params_from_iter(params_vec.iter()), row_to_memory_item)
                    {
                        for item in rows.flatten() {
                            by_id.entry(item.id.clone()).or_insert((item, 0.0));
                        }
                    }
                }
            }

            // Re-score every candidate with unified bilingual field overlap + FTS5 fusion.
            let mut scored: Vec<(MemoryItem, f64)> = by_id
                .into_values()
                .filter_map(|(item, fts_score)| {
                    let overlap = score_memory_bilingual_overlap(
                        &item,
                        &trimmed,
                        &ascii_terms,
                        &cjk_terms,
                    );
                    let fused = fuse_bilingual_scores(fts_score, overlap);
                    (fused > 0.05).then_some((item, fused))
                })
                .collect();

            scored.sort_by(|a, b| {
                b.1.partial_cmp(&a.1)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| b.0.updated_at_ms.cmp(&a.0.updated_at_ms))
            });
            scored.truncate(cap);
            Ok(scored)
        })
    }

    fn list_memory_for_namespaces(
        conn: &Connection,
        namespaces: Option<&[&str]>,
        limit: usize,
    ) -> Result<Vec<MemoryItem>, StoreError> {
        let (ns_clause, ns_params) = build_in_filter_sql("namespace", namespaces, 1);
        let sql = format!(
            "SELECT id, namespace, title, content, tags_json, created_at_ms, updated_at_ms
             FROM memory_items
             WHERE 1=1{ns_clause}
             ORDER BY updated_at_ms DESC
             LIMIT {}",
            limit.max(1)
        );
        query_vec(conn, &sql, params_from_iter(ns_params.iter()), row_to_memory_item)
    }

    pub fn delete_memory(&self, id: &str) -> Result<bool, StoreError> {
        self.run_write_tx(|tx| {
            let n = tx.execute("DELETE FROM memory_items WHERE id = ?1", params![id])?;
            tx.execute("DELETE FROM memory_fts WHERE id = ?1", params![id])?;
            tx.execute("DELETE FROM kv WHERE key = ?1", [format!("memory_meta:{id}")])?;
            tx.execute("DELETE FROM kv WHERE key = ?1", [format!("mem_meta:{id}")])?;
            tx.execute("DELETE FROM module_records WHERE kind = 'memory_meta' AND id = ?1", [id])?;
            Ok(n > 0)
        })
    }

    // --- KV Settings / Model Config ---

    /// Atomically write a JSON KV value only if the stored JSON object's `"revision"` field
    /// matches `expected_revision` (missing `"revision"` is treated as `0`).
    ///
    /// - `expected_revision == None`: succeeds only if no row currently exists for `key`.
    /// - `expected_revision == Some(exp)`: succeeds if either no row exists and `exp == 0`,
    ///   or the existing row's `"revision"` equals `exp`.
    ///
    /// Returns `Ok(true)` if the write was committed, or `Ok(false)` on a concurrent revision conflict.
    pub fn set_kv_cas_json_revision(
        &self,
        key: &str,
        value: &Value,
        expected_revision: Option<u64>,
    ) -> Result<bool, StoreError> {
        let raw = serde_json::to_string(value)?;
        let ts = now_ms();
        self.run_write_tx(|tx| {
            let existing: Option<String> = tx
                .query_row("SELECT value_json FROM kv WHERE key = ?1", params![key], |r| {
                    r.get(0)
                })
                .optional()?;
            let allowed = match (existing, expected_revision) {
                (None, None) | (None, Some(0)) => true,
                (None, Some(_)) => false,
                (Some(_), None) => false,
                (Some(cur_raw), Some(exp)) => {
                    let cur_rev = serde_json::from_str::<Value>(&cur_raw)
                        .ok()
                        .and_then(|v| v.get("revision").and_then(|r| r.as_u64()))
                        .unwrap_or(0);
                    cur_rev == exp
                }
            };
            if !allowed {
                return Ok(false);
            }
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
        self.with_conn(|conn| {
            query_json_opt(conn, "SELECT value_json FROM kv WHERE key = ?1", params![key])
        })
    }

    /// Consume an observed value without deleting a newer write from another process.
    pub fn delete_kv_if_unchanged(&self, key: &str, expected: &Value) -> Result<bool, StoreError> {
        let raw = serde_json::to_string(expected)?;
        self.with_write_conn(|conn| {
            exec_affected(
                conn,
                "DELETE FROM kv WHERE key=?1 AND value_json=?2",
                params![key, raw],
            )
        })
    }

    pub fn delete_kv(&self, key: &str) -> Result<bool, StoreError> {
        self.with_write_conn(|conn| {
            exec_affected(conn, "DELETE FROM kv WHERE key = ?1", params![key])
        })
    }

    /// List all KV entries whose key begins with `prefix` (case-sensitive, ordered by key).
    pub fn list_kv_prefix(&self, prefix: &str) -> Result<Vec<(String, Value)>, StoreError> {
        self.with_conn(|conn| {
            let rows = query_prefix_pairs(conn, "kv", "key", "value_json", prefix, None)?;
            Ok(rows
                .into_iter()
                .filter_map(|(k, raw)| serde_json::from_str::<Value>(&raw).ok().map(|v| (k, v)))
                .collect())
        })
    }

    // --- MCP Servers ---

    pub fn upsert_mcp_server(&self, cfg: &McpServerConfig) -> Result<(), StoreError> {
        self.with_write_tx(|tx| tx.upsert_mcp_server(cfg))
    }

    pub fn list_mcp_servers(&self) -> Result<Vec<McpServerConfig>, StoreError> {
        Ok(self.list_mcp_servers_with_revisions()?.into_iter().map(|(cfg, _)| cfg).collect())
    }

    pub fn list_mcp_servers_with_revisions(&self) -> Result<Vec<(McpServerConfig, i64)>, StoreError> {
        self.with_conn(|conn| read_mcp_rows(conn))
    }

    pub fn delete_mcp_server(&self, id: &str) -> Result<bool, StoreError> {
        self.with_write_tx(|tx| tx.delete_mcp_server(id))
    }

    // --- Unified Generic Business-Module CRUD (Eliminates 15K+ lines of v1 DTO boilerplate!) ---

    pub fn put_module_record<T: Serialize>(
        &self,
        kind: &str,
        id: &str,
        record: &T,
    ) -> Result<(), StoreError> {
        if kind == "durable_task" {
            return self.with_write_tx(|tx| tx.put_module_record(kind, id, record));
        }
        self.with_write_conn(|conn| upsert_module_record_conn(conn, kind, id, record))
    }

    /// Register a new identity without replacing another source's contents or access policy.
    pub fn insert_module_record<T: Serialize>(
        &self,
        kind: &str,
        id: &str,
        record: &T,
    ) -> Result<bool, StoreError> {
        let raw = serde_json::to_string(record)?;
        self.with_write_conn(|conn| {
            Ok(conn.execute(
                "INSERT INTO module_records(kind,id,json,updated_at_ms) VALUES(?1,?2,?3,?4) ON CONFLICT(kind,id) DO NOTHING",
                params![kind,id,raw,now_ms()],
            )? == 1)
        })
    }

    /// Read, check and update one module record under the same SQLite writer lock.
    /// Returning false leaves the record untouched and yields None.
    pub fn update_module_record<T: Serialize + DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
        update: impl FnOnce(&mut T) -> bool,
    ) -> Result<Option<T>, StoreError> {
        self.run_write_tx(|tx| {
            let Some(mut record): Option<T> = query_json_opt(
                tx,
                "SELECT json FROM module_records WHERE kind=?1 AND id=?2",
                params![kind, id],
            )? else {
                return Ok(None);
            };
            if !update(&mut record) {
                return Ok(None);
            }
            tx.execute(
                "UPDATE module_records SET json=?3, updated_at_ms=?4 WHERE kind=?1 AND id=?2",
                params![kind, id, serde_json::to_string(&record)?, now_ms()],
            )?;
            Ok(Some(record))
        })
    }

    pub fn get_module_record<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
    ) -> Result<Option<T>, StoreError> {
        self.with_conn(|conn| {
            query_json_opt(
                conn,
                "SELECT json FROM module_records WHERE kind = ?1 AND id = ?2",
                params![kind, id],
            )
        })
    }

    pub fn list_module_records<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>, StoreError> {
        self.with_conn(|conn| {
            let rows = query_vec(
                conn,
                "SELECT id, json FROM module_records WHERE kind = ?1 ORDER BY updated_at_ms DESC",
                params![kind],
                row_to_string_pair,
            )?;
            Ok(decode_module_records(kind, rows))
        })
    }

    /// Indexed B-tree range scan on `PRIMARY KEY (kind, id)` for records whose `id` starts with `id_prefix`.
    pub fn list_module_records_with_prefix<T: DeserializeOwned>(
        &self,
        kind: &str,
        id_prefix: &str,
    ) -> Result<Vec<T>, StoreError> {
        if id_prefix.is_empty() {
            return self.list_module_records(kind);
        }
        self.with_conn(|conn| {
            let rows = query_prefix_pairs(
                conn,
                "module_records",
                "id",
                "json",
                id_prefix,
                Some(("kind", kind)),
            )?;
            Ok(decode_module_records(kind, rows))
        })
    }

    pub fn delete_module_record(&self, kind: &str, id: &str) -> Result<bool, StoreError> {
        self.with_write_conn(|conn| {
            exec_affected(
                conn,
                "DELETE FROM module_records WHERE kind = ?1 AND id = ?2",
                params![kind, id],
            )
        })
    }

    // --- Sync Engine (Changes & Peer Cursors) ---

    pub fn record_sync_change(&self, record: &SyncChangeRecord) -> Result<(), StoreError> {
        self.with_write_conn(|conn| {
            conn.execute(
                "INSERT INTO sync_changes (id, scope, entity_kind, entity_id, payload_json, created_at_ms, resolved)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(id) DO UPDATE SET
                   scope = excluded.scope,
                   entity_kind = excluded.entity_kind,
                   entity_id = excluded.entity_id,
                   payload_json = excluded.payload_json,
                   created_at_ms = excluded.created_at_ms,
                   resolved = excluded.resolved",
                params![
                    record.id,
                    record.scope,
                    record.entity_kind,
                    record.entity_id,
                    record.payload_json,
                    record.created_at_ms,
                    i64::from(record.resolved),
                ],
            )?;
            Ok(())
        })
    }

    pub fn list_pending_sync_changes(
        &self,
        scope: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SyncChangeRecord>, StoreError> {
        self.with_conn(|conn| {
            query_vec(
                conn,
                "SELECT id, scope, entity_kind, entity_id, payload_json, created_at_ms, resolved
                 FROM sync_changes
                 WHERE resolved = 0
                   AND (?1 IS NULL OR scope = ?1)
                 ORDER BY created_at_ms ASC, id ASC
                 LIMIT ?2",
                params![scope, limit.max(1) as i64],
                |r| {
                    Ok(SyncChangeRecord {
                        id: r.get(0)?,
                        scope: r.get(1)?,
                        entity_kind: r.get(2)?,
                        entity_id: r.get(3)?,
                        payload_json: r.get(4)?,
                        created_at_ms: r.get(5)?,
                        resolved: r.get::<_, i64>(6)? != 0,
                    })
                },
            )
        })
    }

    pub fn resolve_sync_change(&self, id: &str) -> Result<bool, StoreError> {
        self.with_write_conn(|conn| {
            exec_affected(conn, "UPDATE sync_changes SET resolved = 1 WHERE id = ?1", params![id])
        })
    }

    pub fn get_sync_cursor(&self, peer_id: &str) -> Result<Option<String>, StoreError> {
        self.with_conn(|conn| {
            conn.query_row(
                "SELECT cursor FROM sync_cursors WHERE peer_id = ?1",
                params![peer_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(StoreError::from)
        })
    }

    pub fn save_sync_cursor(&self, peer_id: &str, cursor: &str) -> Result<(), StoreError> {
        let ts = now_ms();
        self.with_write_conn(|conn| {
            conn.execute(
                "INSERT INTO sync_cursors (peer_id, cursor, updated_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(peer_id) DO UPDATE SET
                   cursor = excluded.cursor,
                   updated_at_ms = excluded.updated_at_ms",
                params![peer_id, cursor, ts],
            )?;
            Ok(())
        })
    }

    // --- Data Source Document Chunks FTS5 (RAG) ---

    pub fn replace_source_chunks(
        &self,
        source_id: &str,
        chunks: &[DocChunkRecord],
    ) -> Result<usize, StoreError> {
        self.run_write_tx(|tx| {
            delete_source_chunks_tx(tx, source_id)?;
            let mut insert_chunk = tx.prepare_cached(
                "INSERT INTO doc_chunks (id, source_id, path, chunk_index, content, sha256, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            let mut insert_fts = tx.prepare_cached(
                "INSERT INTO doc_chunks_fts (id, source_id, path, content)
                 VALUES (?1, ?2, ?3, ?4)",
            )?;
            for chunk in chunks {
                insert_chunk.execute(params![
                    chunk.id,
                    source_id,
                    chunk.path,
                    chunk.chunk_index,
                    chunk.content,
                    chunk.sha256,
                    chunk.updated_at_ms,
                ])?;
                insert_fts.execute(params![chunk.id, source_id, chunk.path, chunk.content])?;
            }
            Ok(chunks.len())
        })
    }

    pub fn delete_source_chunks(&self, source_id: &str) -> Result<usize, StoreError> {
        self.run_write_tx(|tx| delete_source_chunks_tx(tx, source_id))
    }

    pub fn search_doc_chunks(
        &self,
        source_ids: Option<&[String]>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<DocChunkHit>, StoreError> {
        if source_ids.is_some_and(|ids| ids.is_empty()) {
            return Ok(Vec::new());
        }
        let trimmed = sanitize_search_query(query);
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        let lim = limit.max(1) as i64;
        let query_chunks = |c: &Connection,
                            col: &str,
                            first: String,
                            with_score: bool,
                            build_sql: fn(&str, usize) -> String| {
            let (src_clause, limit_idx, vals) =
                build_filtered_text_params(first, col, source_ids, Some(lim));
            let sql = build_sql(&src_clause, limit_idx);
            query_vec(c, &sql, params_from_iter(vals), |r| {
                row_to_doc_chunk_hit(r, with_score)
            })
        };
        self.with_conn(|conn| {
            run_fts_with_like_fallback(
                conn,
                &trimmed,
                false,
                |c, fts_query| {
                    query_chunks(c, "d.source_id", fts_query, true, |src_clause, limit_idx| {
                        format!(
                            "SELECT d.id, d.source_id, d.path, d.chunk_index, d.content, d.sha256, d.updated_at_ms, bm25(doc_chunks_fts)
                             FROM doc_chunks_fts f
                             JOIN doc_chunks d ON d.id = f.id
                             WHERE doc_chunks_fts MATCH ?1{src_clause}
                             ORDER BY bm25(doc_chunks_fts) ASC, d.updated_at_ms DESC, d.chunk_index ASC
                             LIMIT ?{limit_idx}"
                        )
                    })
                },
                |c, like_pat| {
                    query_chunks(c, "source_id", like_pat, false, |src_clause, limit_idx| {
                        format!(
                            "SELECT id, source_id, path, chunk_index, content, sha256, updated_at_ms
                             FROM doc_chunks
                             WHERE (path LIKE ?1 ESCAPE '\\' OR content LIKE ?1 ESCAPE '\\'){src_clause}
                             ORDER BY updated_at_ms DESC, chunk_index ASC
                             LIMIT ?{limit_idx}"
                        )
                    })
                },
            )
        })
    }

    // --- Code Memory (Tree-sitter AST Index & Call Graph) ---

    pub fn get_code_file_hashes(
        &self,
        workspace_root: &str,
    ) -> Result<HashMap<String, String>, StoreError> {
        self.with_conn(|conn| {
            let pairs = query_vec(
                conn,
                "SELECT rel_path, sha256 FROM code_files WHERE workspace_root = ?1",
                params![workspace_root],
                row_to_string_pair,
            )?;
            Ok(pairs.into_iter().collect())
        })
    }

    pub fn replace_code_file_index(
        &self,
        file: &CodeFileRow,
        symbols: &[CodeSymbolRow],
        edges: &[CodeEdgeRow],
    ) -> Result<(), StoreError> {
        self.run_write_tx(|tx| {
            tx.execute(
                "INSERT INTO code_files (workspace_root, rel_path, sha256, language, line_count, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(workspace_root, rel_path) DO UPDATE SET
                   sha256 = excluded.sha256,
                   language = excluded.language,
                   line_count = excluded.line_count,
                   updated_at_ms = excluded.updated_at_ms",
                params![
                    file.workspace_root,
                    file.rel_path,
                    file.sha256,
                    file.language,
                    file.line_count,
                    file.updated_at_ms,
                ],
            )?;
            delete_code_file_index_rows_tx(tx, &file.workspace_root, &file.rel_path)?;
            let mut insert_symbol = tx.prepare_cached(
                "INSERT INTO code_symbols (id, workspace_root, rel_path, name, qualified_name, kind, language, start_line, end_line, signature)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            )?;
            let mut insert_symbol_fts = tx.prepare_cached(
                "INSERT INTO code_symbols_fts (id, workspace_root, rel_path, name, qualified_name, signature)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for sym in symbols {
                insert_symbol.execute(params![
                    sym.id,
                    file.workspace_root,
                    file.rel_path,
                    sym.name,
                    sym.qualified_name,
                    sym.kind,
                    sym.language,
                    sym.start_line,
                    sym.end_line,
                    sym.signature,
                ])?;
                insert_symbol_fts.execute(params![
                    sym.id,
                    file.workspace_root,
                    file.rel_path,
                    sym.name,
                    sym.qualified_name,
                    sym.signature,
                ])?;
            }
            drop(insert_symbol);
            drop(insert_symbol_fts);
            let mut insert_edge = tx.prepare_cached(
                "INSERT INTO code_edges (workspace_root, from_symbol, to_symbol, rel_path, line, edge_kind)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for edge in edges {
                insert_edge.execute(params![
                    file.workspace_root,
                    edge.from_symbol,
                    edge.to_symbol,
                    file.rel_path,
                    edge.line,
                    edge.edge_kind,
                ])?;
            }
            Ok(())
        })
    }

    pub fn prune_missing_code_files(
        &self,
        workspace_root: &str,
        existing_rel_paths: &HashSet<String>,
    ) -> Result<usize, StoreError> {
        self.run_write_tx(|tx| {
            let indexed_paths = query_vec(
                tx,
                "SELECT rel_path FROM code_files WHERE workspace_root = ?1",
                params![workspace_root],
                |r| r.get::<_, String>(0),
            )?;
            let mut pruned = 0usize;
            for rel_path in indexed_paths {
                if existing_rel_paths.contains(&rel_path) {
                    continue;
                }
                delete_code_file_index_rows_tx(tx, workspace_root, &rel_path)?;
                tx.execute(
                    "DELETE FROM code_files WHERE workspace_root = ?1 AND rel_path = ?2",
                    params![workspace_root, rel_path],
                )?;
                pruned += 1;
            }
            Ok(pruned)
        })
    }

    pub fn search_code_symbols(
        &self,
        workspace_root: &str,
        query: &str,
        kind: Option<&str>,
        limit: usize,
    ) -> Result<Vec<CodeSymbolRow>, StoreError> {
        let trimmed = sanitize_search_query(query);
        let lim = limit.max(1) as i64;
        self.with_conn(|conn| {
            if trimmed.is_empty() {
                return query_vec(
                    conn,
                    "SELECT id, workspace_root, rel_path, name, qualified_name, kind, language, start_line, end_line, signature
                     FROM code_symbols
                     WHERE workspace_root = ?1
                       AND (?2 IS NULL OR kind = ?2)
                     ORDER BY rel_path ASC, start_line ASC
                     LIMIT ?3",
                    params![workspace_root, kind, lim],
                    row_to_code_symbol,
                );
            }
            // Substring fallback handles partial identifier prefixes (e.g. `parse_st`) and CJK.
            run_fts_with_like_fallback(
                conn,
                &trimmed,
                true,
                |c, fts_query| {
                    query_vec(
                        c,
                        "SELECT s.id, s.workspace_root, s.rel_path, s.name, s.qualified_name, s.kind, s.language, s.start_line, s.end_line, s.signature
                         FROM code_symbols_fts f
                         JOIN code_symbols s ON s.id = f.id
                         WHERE code_symbols_fts MATCH ?1
                           AND s.workspace_root = ?2
                           AND (?3 IS NULL OR s.kind = ?3)
                         ORDER BY bm25(code_symbols_fts) ASC, s.rel_path ASC, s.start_line ASC
                         LIMIT ?4",
                        params![fts_query, workspace_root, kind, lim],
                        row_to_code_symbol,
                    )
                },
                |c, like_pat| {
                    query_vec(
                        c,
                        "SELECT id, workspace_root, rel_path, name, qualified_name, kind, language, start_line, end_line, signature
                         FROM code_symbols
                         WHERE workspace_root = ?1
                           AND (?2 IS NULL OR kind = ?2)
                           AND (name LIKE ?3 ESCAPE '\\'
                                OR qualified_name LIKE ?3 ESCAPE '\\'
                                OR signature LIKE ?3 ESCAPE '\\'
                                OR rel_path LIKE ?3 ESCAPE '\\')
                         ORDER BY rel_path ASC, start_line ASC
                         LIMIT ?4",
                        params![workspace_root, kind, like_pat, lim],
                        row_to_code_symbol,
                    )
                },
            )
        })
    }

    pub fn list_code_edges_from(
        &self,
        workspace_root: &str,
        from_symbol: &str,
        limit: usize,
    ) -> Result<Vec<CodeEdgeRow>, StoreError> {
        self.list_code_edges(workspace_root, "from_symbol", from_symbol, limit)
    }

    pub fn list_code_edges_to(
        &self,
        workspace_root: &str,
        to_symbol: &str,
        limit: usize,
    ) -> Result<Vec<CodeEdgeRow>, StoreError> {
        self.list_code_edges(workspace_root, "to_symbol", to_symbol, limit)
    }

    fn list_code_edges(
        &self,
        workspace_root: &str,
        column: &str,
        symbol: &str,
        limit: usize,
    ) -> Result<Vec<CodeEdgeRow>, StoreError> {
        let sql = format!(
            "SELECT workspace_root, from_symbol, to_symbol, rel_path, line, edge_kind
             FROM code_edges
             WHERE workspace_root = ?1 AND {column} = ?2
             ORDER BY rel_path ASC, line ASC
             LIMIT ?3"
        );
        self.with_conn(|conn| {
            query_vec(
                conn,
                &sql,
                params![workspace_root, symbol, limit.max(1) as i64],
                row_to_code_edge,
            )
        })
    }

    pub fn code_index_stats(&self, workspace_root: &str) -> Result<CodeIndexStats, StoreError> {
        self.with_conn(|conn| {
            let (file_count, last_updated_at_ms): (i64, Option<i64>) = conn.query_row(
                "SELECT COUNT(*), MAX(updated_at_ms) FROM code_files WHERE workspace_root = ?1",
                params![workspace_root],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            let symbol_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM code_symbols WHERE workspace_root = ?1",
                params![workspace_root],
                |r| r.get(0),
            )?;
            let edge_count: i64 = conn.query_row(
                "SELECT COUNT(*) FROM code_edges WHERE workspace_root = ?1",
                params![workspace_root],
                |r| r.get(0),
            )?;
            Ok(CodeIndexStats {
                file_count,
                symbol_count,
                edge_count,
                last_updated_at_ms,
            })
        })
    }

    // --- Atomic WAL-Safe Backup & Validated Restore ---

    /// Atomically snapshot the live database (including active WAL frames) using `VACUUM INTO`
    /// into a sibling temp file, then atomically rename over `destination` on success.
    pub fn backup_to(&self, destination: &Path) -> Result<(), StoreError> {
        ensure_parent_dir(destination)?;
        let tmp_dest = temp_sibling_path(destination, "tmp")?;
        let tmp_str = tmp_dest
            .to_str()
            .ok_or_else(|| StoreError::Other("non-UTF8 backup destination path".into()))?;
        let res: Result<(), StoreError> = (|| {
            self.with_conn(|conn| {
                conn.execute("VACUUM INTO ?1", params![tmp_str])?;
                Ok(())
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp_dest, std::fs::Permissions::from_mode(0o600))?;
            }
            std::fs::rename(&tmp_dest, destination)?;
            Ok(())
        })();
        if let Err(e) = res {
            let _ = std::fs::remove_file(&tmp_dest);
            return Err(e);
        }
        Ok(())
    }

    /// Validate a backup SQLite file (`PRAGMA integrity_check`, Nola `application_id`, and
    /// presence of the `sessions` table) before atomically copying & renaming it to `dest_path`.
    pub fn restore_from_backup(backup_path: &Path, dest_path: &Path) -> Result<(), StoreError> {
        if !backup_path.is_file() {
            return Err(StoreError::Other(format!(
                "backup file does not exist: {}",
                backup_path.display()
            )));
        }
        ensure_parent_dir(dest_path)?;
        let tmp_dest = temp_sibling_path(dest_path, "restore")?;
        if let Err(e) = std::fs::copy(backup_path, &tmp_dest) {
            let _ = std::fs::remove_file(&tmp_dest);
            return Err(StoreError::Io(e));
        }

        // Validate the staged copy (SQLite FTS5 `PRAGMA integrity_check` requires a writable
        // handle to validate virtual-table inverted indices, so validating the staged copy
        // keeps `backup_path` completely untouched while running full FTS5 integrity checks).
        let validation: Result<(), StoreError> = (|| {
            let conn = Connection::open_with_flags(&tmp_dest, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
            let results = query_vec(&conn, "PRAGMA integrity_check;", [], |r| r.get::<_, String>(0))?;
            if results.is_empty() || !results.iter().all(|s| s.eq_ignore_ascii_case("ok")) {
                return Err(StoreError::Other(format!(
                    "backup integrity_check failed: {}",
                    results.join("; ")
                )));
            }
            let app_id = read_pragma_u32(&conn, "PRAGMA application_id;")?;
            if app_id != NOLA_SQLITE_APPLICATION_ID {
                return Err(StoreError::IncompatibleSchema(format!(
                    "backup has foreign application_id 0x{app_id:08X}"
                )));
            }
            let user_ver = read_pragma_u32(&conn, "PRAGMA user_version;")?;
            if user_ver > NOLA_SQLITE_USER_VERSION {
                return Err(StoreError::IncompatibleSchema(format!(
                    "backup schema user_version {user_ver} is newer than supported version {NOLA_SQLITE_USER_VERSION}"
                )));
            }
            if user_ver != NOLA_SQLITE_USER_VERSION {
                return Err(StoreError::IncompatibleSchema(format!(
                    "backup schema user_version {user_ver} is incompatible with supported version {NOLA_SQLITE_USER_VERSION}"
                )));
            }
            let has_sessions: i64 = conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'sessions'",
                [],
                |r| r.get(0),
            )?;
            if has_sessions == 0 {
                return Err(StoreError::IncompatibleSchema(
                    "backup database is missing required 'sessions' table".into(),
                ));
            }
            Ok(())
        })();

        remove_sqlite_sidecars(&tmp_dest);
        if let Err(e) = validation {
            let _ = std::fs::remove_file(&tmp_dest);
            return Err(e);
        }

        if let Ok(f) = std::fs::File::open(&tmp_dest) {
            let _ = f.sync_all();
        }
        // Remove stale WAL/SHM sidecars BEFORE and AFTER replacing the database file.
        remove_sqlite_sidecars(dest_path);
        if let Err(e) = std::fs::rename(&tmp_dest, dest_path) {
            let _ = std::fs::remove_file(&tmp_dest);
            return Err(StoreError::Io(e));
        }
        remove_sqlite_sidecars(dest_path);
        Ok(())
    }
}

fn sanitize_search_query(query: &str) -> String {
    query
        .chars()
        .filter(|&c| c != '\0')
        .collect::<String>()
        .trim()
        .to_string()
}

fn run_fts_with_like_fallback<T>(
    conn: &Connection,
    trimmed: &str,
    fallback_on_ascii: bool,
    run_fts: impl FnOnce(&Connection, String) -> Result<Vec<T>, StoreError>,
    run_like: impl FnOnce(&Connection, String) -> Result<Vec<T>, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let mut out = match build_fts5_or_query(trimmed) {
        Some(fts_query) => run_fts(conn, fts_query)?,
        None => Vec::new(),
    };
    if out.is_empty() && (fallback_on_ascii || !trimmed.is_ascii()) {
        out = run_like(conn, escape_like_pattern(trimmed))?;
    }
    Ok(out)
}

fn build_fts5_or_query(trimmed: &str) -> Option<String> {
    // Bound tokens to 24 to prevent SQLite FTS5 expression-depth errors on long prompts.
    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .filter(|t| !t.is_empty())
        .take(24)
        .map(|tok| format!("\"{}\"", tok.replace('"', "\"\"")))
        .collect();
    (!tokens.is_empty()).then(|| tokens.join(" OR "))
}

fn build_bilingual_fts_query(trimmed: &str, ascii_terms: &[String]) -> Option<String> {
    let mut fts_tokens: Vec<String> = ascii_terms
        .iter()
        .take(20)
        .map(|tok| {
            let esc = tok.replace('"', "\"\"");
            if tok.len() >= 3 && tok.chars().all(|c| c.is_ascii_alphanumeric()) {
                format!("\"{esc}\"*")
            } else {
                format!("\"{esc}\"")
            }
        })
        .collect();
    // Include up to 4 raw non-ASCII whitespace segments so exact CJK terms also hit FTS5.
    for seg in trimmed
        .split_whitespace()
        .filter(|s| !s.is_ascii() && !s.is_empty())
        .take(4)
    {
        fts_tokens.push(format!("\"{}\"", seg.replace('"', "\"\"")));
    }
    (!fts_tokens.is_empty()).then(|| fts_tokens.join(" OR "))
}

fn bm25_to_normalized_score(bm25_raw: f64) -> f64 {
    // SQLite FTS5 bm25() is negative (more negative = stronger match).
    let mag = (-bm25_raw).max(0.0);
    (mag / (mag + 3.0)).clamp(0.18, 1.0)
}

fn fuse_bilingual_scores(fts_score: f64, overlap: f64) -> f64 {
    if fts_score > 0.0 && overlap > 0.0 {
        (fts_score.max(overlap) + 0.25 * fts_score.min(overlap)).min(1.0)
    } else if overlap > 0.0 {
        overlap
    } else {
        fts_score * 0.65
    }
}

fn escape_like_pattern(trimmed: &str) -> String {
    format!("%{}%", escape_sql_like(trimmed))
}

fn extract_searchable_event_text(payload: &Value) -> String {
    const MAX_BYTES: usize = 32_768;
    const MAX_DEPTH: usize = 16;

    fn visit(val: &Value, depth: usize, out: &mut String) {
        if depth > MAX_DEPTH || out.len() >= MAX_BYTES {
            return;
        }
        match val {
            Value::String(s) => {
                let t = s.trim();
                if t.is_empty() || t.starts_with("data:") && t.len() > 256 {
                    return;
                }
                if !out.is_empty() {
                    out.push(' ');
                }
                let remaining = MAX_BYTES.saturating_sub(out.len());
                if t.len() <= remaining {
                    out.push_str(t);
                } else {
                    let mut end = remaining;
                    while end > 0 && !t.is_char_boundary(end) {
                        end -= 1;
                    }
                    out.push_str(&t[..end]);
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    visit(item, depth + 1, out);
                    if out.len() >= MAX_BYTES {
                        break;
                    }
                }
            }
            Value::Object(map) => {
                for (k, v) in map {
                    if matches!(
                        k.as_str(),
                        "image_base64" | "audio_base64" | "data_url" | "base64" | "bytes_b64"
                    ) {
                        continue;
                    }
                    visit(v, depth + 1, out);
                    if out.len() >= MAX_BYTES {
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    let mut out = String::new();
    visit(payload, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nola_types::{GoalRecord, GoalStatus};
    use serde_json::json;

    fn test_session(id: &str, title: &str, ws: &str, ts: i64) -> Session {
        Session {
            id: id.into(), title: title.into(), workspace_root: ws.into(),
            model_connection: None, model_id: None, created_at_ms: ts, updated_at_ms: ts,
        }
    }

    fn test_memory(id: &str, ns: &str, title: &str, content: &str, tags: &[&str], created: i64, updated: i64) -> MemoryItem {
        MemoryItem {
            id: id.into(), namespace: ns.into(), title: title.into(), content: content.into(),
            tags: tags.iter().map(|s| (*s).to_string()).collect(),
            created_at_ms: created, updated_at_ms: updated,
        }
    }

    fn test_goal(id: &str, title: &str, objective: &str, ws: &str, notes: &[&str], created: i64, updated: i64) -> GoalRecord {
        GoalRecord {
            id: id.into(), title: title.into(), objective: objective.into(), workspace_root: ws.into(),
            status: GoalStatus::Running, progress_notes: notes.iter().map(|s| (*s).to_string()).collect(),
            created_at_ms: created, updated_at_ms: updated,
        }
    }

    fn test_chunk(id: &str, source_id: &str, path: &str, chunk_index: i64, content: &str, sha256: &str, updated_at_ms: i64) -> DocChunkRecord {
        DocChunkRecord {
            id: id.into(), source_id: source_id.into(), path: path.into(), chunk_index,
            content: content.into(), sha256: sha256.into(), updated_at_ms,
        }
    }

    #[test]
    fn delete_memory_cleans_all_sidecar_metadata_including_mem_meta() {
        let store = Store::open_in_memory().unwrap();
        let item = test_memory("mem-sidecar-del", "global:fact", "Title", "Body", &["tag"], 100, 100);
        store.upsert_memory(&item).unwrap();
        store.set_kv("mem_meta:mem-sidecar-del", &json!({"importance": 0.9})).unwrap();
        store.set_kv("memory_meta:mem-sidecar-del", &json!({"importance": 0.9})).unwrap();
        store
            .put_module_record("memory_meta", "mem-sidecar-del", &json!({"importance": 0.9}))
            .unwrap();

        assert!(store.delete_memory("mem-sidecar-del").unwrap());
        assert!(store.get_kv("mem_meta:mem-sidecar-del").unwrap().is_none());
        assert!(store.get_kv("memory_meta:mem-sidecar-del").unwrap().is_none());
        assert!(store
            .get_module_record::<Value>("memory_meta", "mem-sidecar-del")
            .unwrap()
            .is_none());
    }

    fn test_sync_change(id: &str, scope: &str, entity_kind: &str, entity_id: &str, created_at_ms: i64) -> SyncChangeRecord {
        SyncChangeRecord {
            id: id.into(), scope: scope.into(), entity_kind: entity_kind.into(), entity_id: entity_id.into(),
            payload_json: r#"{"op":"upsert"}"#.into(), created_at_ms, resolved: false,
        }
    }

    fn test_code_file(ws: &str, rel_path: &str, sha256: &str, line_count: i64, ts: i64) -> CodeFileRow {
        CodeFileRow {
            workspace_root: ws.into(), rel_path: rel_path.into(), sha256: sha256.into(),
            language: "rust".into(), line_count, updated_at_ms: ts,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn test_code_symbol(ws: &str, rel_path: &str, name: &str, qualified_name: &str, kind: &str, start_line: i64, end_line: i64, signature: &str) -> CodeSymbolRow {
        CodeSymbolRow {
            id: format!("sym:{name}"), workspace_root: ws.into(), rel_path: rel_path.into(),
            name: name.into(), qualified_name: qualified_name.into(), kind: kind.into(),
            language: "rust".into(), start_line, end_line, signature: signature.into(),
        }
    }

    fn seed_schema_db(path: &Path, user_version: u32) {
        let conn = Connection::open(path).unwrap();
        conn.execute_batch(&format!(
            "PRAGMA application_id = {NOLA_SQLITE_APPLICATION_ID};
             PRAGMA user_version = {user_version};
             CREATE TABLE sessions (id TEXT PRIMARY KEY, title TEXT NOT NULL);"
        ))
        .unwrap();
    }

    #[test]
    fn per_scope_event_pruning_never_evicts_quiet_scopes_and_signals_resync() {
        let store = Store::open_in_memory().unwrap();
        // Quiet scope A writes 2 events
        store
            .append_event("scope_a", "msg", json!({"n": 1}), 5)
            .unwrap();
        store
            .append_event("scope_a", "msg", json!({"n": 2}), 5)
            .unwrap();

        // Noisy scope B writes 10 events with cap = 3
        for i in 1..=10 {
            store
                .append_event("scope_b", "delta", json!({"n": i}), 3)
                .unwrap();
        }

        // Scope A MUST still have all 2 events intact!
        match store.events_after("scope_a", 0, 50).unwrap() {
            EventPage::Events(ev) => assert_eq!(ev.len(), 2),
            other => panic!("unexpected resync on quiet scope A: {other:?}"),
        }

        // Scope B cursor 2 fell behind retention [8..=10] -> ResyncRequired
        assert_eq!(
            store.events_after("scope_b", 2, 50).unwrap(),
            EventPage::ResyncRequired {
                earliest_retained_seq: 8,
                latest_seq: 10
            }
        );

        // Scope B from seq 7 returns 8, 9, 10
        match store.events_after("scope_b", 7, 50).unwrap() {
            EventPage::Events(ev) => {
                let seqs: Vec<i64> = ev.into_iter().map(|e| e.seq).collect();
                assert_eq!(seqs, vec![8, 9, 10]);
            }
            other => panic!("expected events, got {other:?}"),
        }
    }

    #[test]
    fn fts5_memory_and_generic_module_crud_and_atomic_backup() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nola.db");
        let backup_path = dir.path().join("backup.db");
        let store = Store::open(&db_path).unwrap();

        store
            .upsert_memory(&test_memory(
                "m1",
                "project",
                "KV cache stability",
                "Never emit mid-conversation system role messages",
                &["llm", "cache"],
                1,
                2,
            ))
            .unwrap();
        let hits = store.search_memory("KV cache", Some("project"), 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "m1");

        let goal = test_goal(
            "g1",
            "Ship v2",
            "Lean 8-crate rewrite",
            "/tmp/ws",
            &["nola-store done"],
            10,
            20,
        );
        store.put_module_record("goal", &goal.id, &goal).unwrap();
        let loaded: GoalRecord = store.get_module_record("goal", "g1").unwrap().unwrap();
        assert_eq!(loaded, goal);

        // Atomic WAL-safe backup preserves active data
        store.backup_to(&backup_path).unwrap();
        let restored = Store::open(&backup_path).unwrap();
        let restored_goal: GoalRecord = restored.get_module_record("goal", "g1").unwrap().unwrap();
        assert_eq!(restored_goal, goal);
    }

    #[test]
    fn sqlite_pragmas_foreign_db_rejection_and_backup_restore() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nola.db");
        let store = Store::open(&db_path).unwrap();
        store
            .with_conn(|conn| {
                let app_id: i64 = conn.query_row("PRAGMA application_id;", [], |r| r.get(0))?;
                let user_ver: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
                let sync_mode: i64 = conn.query_row("PRAGMA synchronous;", [], |r| r.get(0))?;
                assert_eq!(app_id as u32, NOLA_SQLITE_APPLICATION_ID);
                assert_eq!(user_ver as u32, NOLA_SQLITE_USER_VERSION);
                assert_eq!(sync_mode, 1, "PRAGMA synchronous must be NORMAL (1) in WAL mode");
                Ok(())
            })
            .unwrap();

        // Reject foreign SQLite database with non-zero foreign application_id
        let foreign_path = dir.path().join("foreign.db");
        {
            let conn = Connection::open(&foreign_path).unwrap();
            conn.execute_batch("PRAGMA application_id = 0x12345678; CREATE TABLE other (id INT);")
                .unwrap();
        }
        assert!(Store::open(&foreign_path).is_err());

        // An unmarked database belongs to its owner, even when a table name matches.
        let unmarked = dir.path().join("unmarked.db");
        let conn = Connection::open(&unmarked).unwrap();
        conn.execute_batch("CREATE TABLE sessions (id INTEGER); INSERT INTO sessions VALUES (42);")
            .unwrap();
        assert!(Store::open(&unmarked).is_err());
        for query in ["PRAGMA application_id", "PRAGMA user_version"] {
            assert_eq!(
                conn.query_row(query, [], |r| r.get::<_, i64>(0)).unwrap(),
                0
            );
        }
        assert_eq!(
            conn.query_row("SELECT id FROM sessions", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            42
        );

        // Backup & validated restore_from_backup
        let backup_path = dir.path().join("snap.db");
        let restored_path = dir.path().join("restored.db");
        store.set_kv("k", &json!({"v": 42})).unwrap();
        store.backup_to(&backup_path).unwrap();
        Store::restore_from_backup(&backup_path, &restored_path).unwrap();
        let reopened = Store::open(&restored_path).unwrap();
        assert_eq!(reopened.get_kv("k").unwrap(), Some(json!({"v": 42})));
        // Reject restoring a foreign DB
        assert!(Store::restore_from_backup(&foreign_path, &restored_path).is_err());
    }

    #[test]
    fn list_module_records_skips_corrupt_rows_and_poison_fence_blocks_writes() {
        let store = Store::open_in_memory().unwrap();
        let good = test_goal("g_ok", "Valid", "Keep running", "/tmp", &[], 1, 2);
        store.put_module_record("goal", &good.id, &good).unwrap();
        // Inject one incompatible/corrupt JSON row under the same kind
        store
            .with_conn(|conn| {
                conn.execute(
                    "INSERT INTO module_records (kind, id, json, updated_at_ms) VALUES (?1, ?2, ?3, ?4)",
                    params!["goal", "g_bad", r#"{"wrong_schema": true}"#, 3i64],
                )?;
                Ok(())
            })
            .unwrap();

        let listed: Vec<GoalRecord> = store.list_module_records("goal").unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, "g_ok");

        // Trigger connection poison fence and verify subsequent writes fail closed while reads work
        store
            .with_conn(|conn| {
                store.poison_connection(conn);
                Ok(())
            })
            .unwrap();
        assert!(store.is_poisoned());
        assert!(store.set_kv("blocked", &json!(1)).is_err());
        assert!(store.append_event("s", "k", json!({}), 10).is_err());
        // Reads still succeed under query_only
        assert_eq!(store.list_module_records::<GoalRecord>("goal").unwrap().len(), 1);
        assert!(store.events_after("s", 0, 10).is_ok());
    }

    #[test]
    fn delete_session_cleans_kv_append_updates_timestamp_and_cjk_escapes_backslash() {
        let store = Store::open_in_memory().unwrap();
        store.upsert_session(&test_session("s1", "Initial", "/tmp", 100)).unwrap();
        for (k, v) in [
            ("session_state:s1", json!({"ok": true})),
            ("todos:s1", json!({"todos": []})),
            ("plan:s1", json!({"title": "p"})),
        ] {
            store.set_kv(k, &v).unwrap();
        }

        let host_reference = "product_setting:web_host_chat_session/";
        for id in ["s1", "s2"] {
            store.set_kv(&format!("{host_reference}{id}"), &json!({"preview": id})).unwrap();
        }
        let ev = store.append_event("s1", "msg", json!({"x": 1}), 10).unwrap();
        let sess = store.get_session("s1").unwrap().unwrap();
        assert_eq!(sess.updated_at_ms, ev.created_at_ms);
        assert!(sess.updated_at_ms > 100);

        store.delete_session("s1").unwrap();
        assert!(store.get_session("s1").unwrap().is_none());
        for k in ["session_state:s1", "todos:s1", "plan:s1", &format!("{host_reference}s1")] {
            assert!(store.get_kv(k).unwrap().is_none());
        }
        assert_eq!(store.get_kv(&format!("{host_reference}s2")).unwrap(), Some(json!({"preview": "s2"})));

        // CJK LIKE fallback properly escapes backslash before % and _
        store
            .upsert_memory(&test_memory("cjk1", "default", "路径", r"测试\foo%bar_baz内容", &[], 1, 1))
            .unwrap();
        let hits = store.search_memory(r"测试\foo%bar_baz", Some("default"), 10).unwrap();
        assert_eq!(hits.len(), 1);
        let miss = store.search_memory(r"测试\fooXbarYbaz", Some("default"), 10).unwrap();
        assert!(miss.is_empty());
    }

    #[test]
    fn fail_closed_rejects_v1_and_future_schemas_in_open_and_restore_without_modification() {
        let dir = tempfile::tempdir().unwrap();

        // 1. Legacy v1 database (application_id = NOLA, user_version = 1)
        let v1_path = dir.path().join("legacy_v1.db");
        seed_schema_db(&v1_path, 1);
        let err = Store::open(&v1_path).err().unwrap();
        assert!(
            matches!(err, StoreError::IncompatibleSchema(_)),
            "expected IncompatibleSchema for v1 db, got {err:?}"
        );
        // Verify v1 DB was NEVER upgraded or modified
        {
            let conn = Connection::open(&v1_path).unwrap();
            assert_eq!(
                read_pragma_u32(&conn, "PRAGMA user_version;").unwrap(),
                1,
                "v1 database user_version must remain untouched"
            );
        }

        // 2. Future schema database (user_version = 99)
        let future_path = dir.path().join("future_v99.db");
        seed_schema_db(&future_path, 99);
        assert!(matches!(
            Store::open(&future_path).err().unwrap(),
            StoreError::IncompatibleSchema(_)
        ));

        // 3. restore_from_backup rejects both v1 and future backups BEFORE overwriting dest_path
        let dest_path = dir.path().join("live_v2.db");
        {
            let live = Store::open(&dest_path).unwrap();
            live.set_kv("sentinel", &json!("intact")).unwrap();
        }
        assert!(matches!(
            Store::restore_from_backup(&v1_path, &dest_path).unwrap_err(),
            StoreError::IncompatibleSchema(_)
        ));
        assert!(matches!(
            Store::restore_from_backup(&future_path, &dest_path).unwrap_err(),
            StoreError::IncompatibleSchema(_)
        ));

        // Verify live_v2.db was untouched
        let reopened = Store::open(&dest_path).unwrap();
        assert_eq!(reopened.get_kv("sentinel").unwrap(), Some(json!("intact")));
    }

    #[test]
    fn events_fts_search_recall_cjk_pruning_truncation_and_session_delete() {
        let store = Store::open_in_memory().unwrap();
        store.upsert_session(&test_session("s1", "Main", "/ws", 1)).unwrap();

        let e1 = store
            .append_event(
                "s1",
                "user_message",
                json!({"text": "Investigate SQLite WAL checkpoint contention"}),
                10,
            )
            .unwrap();
        let e2 = store
            .append_event(
                "s1",
                "assistant_message",
                json!({"text": "中文检索测试：数据库索引与召回方案"}),
                10,
            )
            .unwrap();
        let e3 = store
            .append_event(
                "s1",
                "assistant_message",
                json!({"text": "Second step uses truncate cleanup check"}),
                10,
            )
            .unwrap();
        store
            .append_event(
                "s2",
                "user_message",
                json!({"text": "Unrelated scope SQLite checkpoint discussion"}),
                10,
            )
            .unwrap();

        // Scoped FTS5 search
        let hits = store
            .search_events_fts(Some("s1"), "SQLite checkpoint", 10)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].seq, e1.seq);

        // Cross-scope FTS5 search
        let all_hits = store
            .search_events_fts(None, "SQLite checkpoint", 10)
            .unwrap();
        assert_eq!(all_hits.len(), 2);

        // CJK LIKE fallback
        let cjk_hits = store
            .search_events_fts(Some("s1"), "数据库索引", 10)
            .unwrap();
        assert_eq!(cjk_hits.len(), 1);
        assert_eq!(cjk_hits[0].seq, e2.seq);

        // read_event_range inclusive from_seq
        let range = store.read_event_range("s1", e2.seq, 10).unwrap();
        assert_eq!(
            range.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![e2.seq, e3.seq]
        );

        // Truncation cleans events_fts
        let removed = store.truncate_events_from("s1", e3.seq).unwrap();
        assert_eq!(removed, 1);
        let reset = store.latest_event_sequence("s1").unwrap();
        assert!(matches!(
            store.events_after("s1", e3.seq, 10).unwrap(),
            EventPage::ResyncRequired { latest_seq, .. } if latest_seq == reset
        ));
        let EventPage::Events(prefix) = store.events_after("s1", 0, 10).unwrap() else {
            panic!("the retained prefix must remain readable");
        };
        assert_eq!(prefix.last().unwrap().seq, e2.seq);
        let replacement = store.append_event("s1", "chat_user", json!({"text":"replacement"}), 10).unwrap();
        let EventPage::Events(delta) = store.events_after("s1", reset, 10).unwrap() else {
            panic!("a refreshed cursor must receive the replacement");
        };
        assert_eq!(delta.len(), 1);
        assert!(replacement.seq > e3.seq);
        assert_eq!(delta[0].seq, replacement.seq);
        assert!(store
            .search_events_fts(Some("s1"), "truncate cleanup", 10)
            .unwrap()
            .is_empty());

        let edited = json!({"text":"amended turn"});
        assert!(store.replace_user_turn("s1", e1.seq, replacement.seq, edited.clone()).unwrap());
        assert!(!store.replace_user_turn("s1", e1.seq, replacement.seq, edited).unwrap());
        let transcript = store.read_event_range("s1", 0, 10).unwrap();
        assert_eq!(transcript.len(), 1);
        assert_eq!(transcript[0].payload["text"], "amended turn");
        assert!(transcript[0].seq > replacement.seq);
        assert!(store.get_kv(&format!("msg_admission:s1:superseded:{}", e1.seq)).unwrap().is_some());

        // Per-scope pruning cleans events_fts
        for i in 0..4 {
            store
                .append_event("s_prune", "msg", json!({"text": format!("prune_token_{i}")}), 2)
                .unwrap();
        }
        assert!(store
            .search_events_fts(Some("s_prune"), "prune_token_0", 10)
            .unwrap()
            .is_empty());
        assert_eq!(
            store
                .search_events_fts(Some("s_prune"), "prune_token_3", 10)
                .unwrap()
                .len(),
            1
        );

        // delete_session cleans events_fts
        store.delete_session("s1").unwrap();
        assert!(store
            .search_events_fts(Some("s1"), "SQLite checkpoint", 10)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn sync_changes_and_cursors_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.get_sync_cursor("peer-a").unwrap(), None);
        store.save_sync_cursor("peer-a", "cur-100").unwrap();
        assert_eq!(
            store.get_sync_cursor("peer-a").unwrap().as_deref(),
            Some("cur-100")
        );
        store.save_sync_cursor("peer-a", "cur-200").unwrap();
        assert_eq!(
            store.get_sync_cursor("peer-a").unwrap().as_deref(),
            Some("cur-200")
        );

        let c1 = test_sync_change("chg-1", "memory", "memory_item", "m1", 10);
        let c2 = test_sync_change("chg-2", "sessions", "session", "s1", 20);
        store.record_sync_change(&c1).unwrap();
        store.record_sync_change(&c2).unwrap();

        let pending_all = store.list_pending_sync_changes(None, 10).unwrap();
        assert_eq!(pending_all, vec![c1.clone(), c2.clone()]);
        let pending_mem = store.list_pending_sync_changes(Some("memory"), 10).unwrap();
        assert_eq!(pending_mem, vec![c1]);

        assert!(store.resolve_sync_change("chg-1").unwrap());
        assert!(!store.resolve_sync_change("missing").unwrap());
        let after = store.list_pending_sync_changes(None, 10).unwrap();
        assert_eq!(after, vec![c2]);
    }

    #[test]
    fn doc_chunks_fts5_replace_search_cjk_and_delete() {
        let store = Store::open_in_memory().unwrap();
        let inserted = store
            .replace_source_chunks(
                "src-a",
                &[
                    test_chunk("c1", "src-a", "docs/architecture.md", 0, "Nola uses SQLite WAL with FTS5 BM25 ranking", "aaa", 100),
                    test_chunk("c2", "src-a", "docs/zh.md", 1, "文档检索支持中文子串回退策略", "bbb", 101),
                ],
            )
            .unwrap();
        assert_eq!(inserted, 2);

        store
            .replace_source_chunks(
                "src-b",
                &[test_chunk("c3", "src-b", "notes/wal.md", 0, "SQLite WAL notes from source B", "ccc", 102)],
            )
            .unwrap();

        let all_hits = store.search_doc_chunks(None, "SQLite WAL", 10).unwrap();
        assert_eq!(all_hits.len(), 2);

        let src_a = ["src-a".to_string()];
        let only_a = store.search_doc_chunks(Some(&src_a), "SQLite WAL", 10).unwrap();
        assert_eq!(only_a.len(), 1);
        assert_eq!(only_a[0].id, "c1");

        // Explicit empty source_ids filter returns empty
        assert!(store.search_doc_chunks(Some(&[]), "SQLite WAL", 10).unwrap().is_empty());

        // CJK LIKE fallback
        let cjk = store.search_doc_chunks(Some(&src_a), "中文子串回退", 10).unwrap();
        assert_eq!(cjk.len(), 1);
        assert_eq!(cjk[0].id, "c2");

        // Replace source-a removes old chunks cleanly
        store
            .replace_source_chunks(
                "src-a",
                &[test_chunk("c4", "src-a", "docs/new.md", 0, "Brand new replacement document", "ddd", 200)],
            )
            .unwrap();
        assert!(store.search_doc_chunks(Some(&src_a), "BM25", 10).unwrap().is_empty());
        assert_eq!(store.search_doc_chunks(Some(&src_a), "replacement", 10).unwrap().len(), 1);

        let deleted = store.delete_source_chunks("src-a").unwrap();
        assert_eq!(deleted, 1);
        assert!(store.search_doc_chunks(Some(&src_a), "replacement", 10).unwrap().is_empty());
    }

    #[test]
    fn code_memory_index_search_edges_stats_and_prune() {
        let store = Store::open_in_memory().unwrap();
        let ws = "/repo/nola";

        let file1 = test_code_file(ws, "src/policy.rs", "hash1", 120, 1000);
        let sym1 = test_code_symbol(
            ws,
            "src/policy.rs",
            "parse_strict",
            "PermissionProfile::parse_strict",
            "function",
            35,
            44,
            "pub fn parse_strict(raw: &str) -> Result<Self, String>",
        );
        let edge1 = CodeEdgeRow {
            workspace_root: ws.into(),
            from_symbol: "daemon::handle_mode".into(),
            to_symbol: "PermissionProfile::parse_strict".into(),
            rel_path: "src/policy.rs".into(),
            line: 40,
            edge_kind: "call".into(),
        };
        store
            .replace_code_file_index(&file1, &[sym1.clone()], &[edge1.clone()])
            .unwrap();

        let file2 = test_code_file(ws, "src/legacy.rs", "hash2", 45, 1050);
        let sym2 = test_code_symbol(
            ws,
            "src/legacy.rs",
            "old_helper",
            "legacy::old_helper",
            "struct",
            1,
            10,
            "pub struct old_helper",
        );
        store.replace_code_file_index(&file2, &[sym2], &[]).unwrap();

        let hashes = store.get_code_file_hashes(ws).unwrap();
        assert_eq!(hashes.get("src/policy.rs").map(String::as_str), Some("hash1"));
        assert_eq!(hashes.get("src/legacy.rs").map(String::as_str), Some("hash2"));

        // FTS5 symbol search + kind filter
        let hits = store
            .search_code_symbols(ws, "parse_strict", Some("function"), 10)
            .unwrap();
        assert_eq!(hits, vec![sym1.clone()]);

        // Substring prefix fallback
        let prefix_hits = store
            .search_code_symbols(ws, "parse_str", None, 10)
            .unwrap();
        assert_eq!(prefix_hits, vec![sym1]);

        // Call graph edges
        let outgoing = store
            .list_code_edges_from(ws, "daemon::handle_mode", 10)
            .unwrap();
        assert_eq!(outgoing, vec![edge1.clone()]);
        let incoming = store
            .list_code_edges_to(ws, "PermissionProfile::parse_strict", 10)
            .unwrap();
        assert_eq!(incoming, vec![edge1]);

        let stats = store.code_index_stats(ws).unwrap();
        assert_eq!(
            stats,
            CodeIndexStats {
                file_count: 2,
                symbol_count: 2,
                edge_count: 1,
                last_updated_at_ms: Some(1050),
            }
        );

        // Prune missing file removes file, symbols, FTS entries, and edges
        let mut keep = HashSet::new();
        keep.insert("src/policy.rs".to_string());
        let pruned = store.prune_missing_code_files(ws, &keep).unwrap();
        assert_eq!(pruned, 1);
        assert!(store
            .search_code_symbols(ws, "old_helper", None, 10)
            .unwrap()
            .is_empty());
        assert_eq!(store.code_index_stats(ws).unwrap().file_count, 1);
    }

    #[test]
    fn with_write_tx_commits_atomically_and_rolls_back_on_error() {
        let store = Store::open_in_memory().unwrap();
        store
            .with_write_tx(|tx| {
                tx.set_kv("tx:k1", &json!({"v": 1}))?;
                tx.put_module_record("tx_kind", "id1", &json!({"name": "ok"}))?;
                assert_eq!(tx.get_kv("tx:k1")?, Some(json!({"v": 1})));
                Ok(())
            })
            .unwrap();
        assert_eq!(store.get_kv("tx:k1").unwrap(), Some(json!({"v": 1})));
        assert_eq!(
            store.get_module_record::<Value>("tx_kind", "id1").unwrap(),
            Some(json!({"name": "ok"}))
        );

        let err: Result<(), StoreError> = store.with_write_tx(|tx| {
            tx.set_kv("tx:k2", &json!({"v": 2}))?;
            tx.delete_kv("tx:k1")?;
            Err(StoreError::Other("abort".into()))
        });
        assert!(err.is_err());
        assert_eq!(store.get_kv("tx:k1").unwrap(), Some(json!({"v": 1})));
        assert_eq!(store.get_kv("tx:k2").unwrap(), None);
    }

    #[test]
    fn list_kv_prefix_matches_exact_case_sensitive_prefix_only() {
        let store = Store::open_in_memory().unwrap();
        for (k, id) in [
            ("current_run:b", "b"),
            ("current_run:a", "a"),
            ("CURRENT_RUN:upper", "u"),
            ("other:key", "o"),
        ] {
            store.set_kv(k, &json!({"id": id})).unwrap();
        }
        let keys: Vec<String> = store
            .list_kv_prefix("current_run:")
            .unwrap()
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert_eq!(keys, vec!["current_run:a", "current_run:b"]);
    }

    #[test]
    fn p1_11_session_mutations_advance_global_conversations_projection_cursor() {
        let store = Store::open_in_memory().unwrap();
        let proj_seq = || store.latest_event_sequence(CONVERSATIONS_PROJECTION_SCOPE).unwrap();
        assert_eq!(proj_seq(), 0);

        let mut s = test_session("sess-sync-1", "Initial", "/tmp/ws", 100);
        s.model_connection = Some("primary".into());
        s.model_id = Some("gpt-5".into());
        store.upsert_session(&s).unwrap();
        let seq_after_upsert = proj_seq();
        assert!(seq_after_upsert >= 1);

        store
            .append_event("sess-sync-1", "chat_user", json!({"content": "hello from cli"}), DEFAULT_MAX_EVENTS_PER_SCOPE)
            .unwrap();
        let seq_after_event = proj_seq();
        assert!(seq_after_event > seq_after_upsert);

        store.delete_session("sess-sync-1").unwrap();
        assert!(proj_seq() > seq_after_event);
    }

    #[test]
    fn p1_11_set_kv_cas_json_revision_rejects_stale_concurrent_writers() {
        let store = Store::open_in_memory().unwrap();
        // Initial write expecting revision 0 succeeds and stores revision 1.
        assert!(store
            .set_kv_cas_json_revision("session_state:s-cas", &json!({"revision": 1, "history": ["turn1"]}), Some(0))
            .unwrap());
        // Concurrent writer A expects revision 1 -> succeeds and writes revision 2.
        assert!(store
            .set_kv_cas_json_revision(
                "session_state:s-cas",
                &json!({"revision": 2, "history": ["turn1", "turn2-winner"]}),
                Some(1),
            )
            .unwrap());
        // Stale concurrent writer B still expecting revision 1 -> rejected cleanly!
        assert!(!store
            .set_kv_cas_json_revision(
                "session_state:s-cas",
                &json!({"revision": 2, "history": ["turn1", "turn2-stale"]}),
                Some(1),
            )
            .unwrap());
        // Winner's state remains intact.
        let stored = store.get_kv("session_state:s-cas").unwrap().unwrap();
        assert_eq!(stored["revision"], 2);
        assert_eq!(stored["history"], json!(["turn1", "turn2-winner"]));
    }

    #[test]
    fn delete_session_removes_projection_events_and_paired_turn_kv_keys() {
        let store = Store::open_in_memory().unwrap();
        let sid = "sess_del_full";
        store.upsert_session(&test_session(sid, "To Delete", "/tmp", now_ms())).unwrap();
        store
            .append_event(&format!("__proj__:{sid}"), "proj_update", json!({"seq": 1}), 100)
            .unwrap();
        let session_kv_entries = [
            (format!("current_run:{sid}"), json!({"id": "r1"})),
            (format!("prepared_in_place_resend:{sid}"), json!({"ok": true})),
            (format!("prepared_edited_resend:{sid}"), json!({"ok": true})),
            (format!("exact_run_invocation:{sid}:inv1"), json!({"ok": true})),
            (format!("msg_admission:{sid}:m1"), json!({"ok": true})),
            (format!("session_draft:{sid}"), json!({"draft_text": "hi"})),
            (format!("session_meta:{sid}"), json!({"permissionProfile": "cautious"})),
            (format!("plan_mode:{sid}"), json!(true)),
            (format!("conv_perm:{sid}"), json!("cautious")),
            (format!("conv_settings:{sid}"), json!("{}")),
        ];
        for (k, v) in &session_kv_entries {
            store.set_kv(k, v).unwrap();
        }
        let nested_receipt = format!("msg_admission:{sid}:sibling:m1");
        store.set_kv(&nested_receipt, &json!({"conversation_id":format!("{sid}:sibling")})).unwrap();
        // Unrelated session key must survive
        store.set_kv("msg_admission:other_sess:m1", &json!({"keep": true})).unwrap();

        for (owner, run) in [(sid, "r1"), ("other_sess", "r2")] {
            let identity = json!({"conversation_id":owner,"submission_id":run,"run_id":run,"client_id":"phone"});
            store.set_kv(&format!("remote_sub_server_receipt:{owner}:{run}"), &json!({"identity":identity})).unwrap();
            store.set_kv(&format!("source_submission:h:phone:{owner}:{run}"), &json!({"identity":identity,"request_digest":"shared"})).unwrap();
            store.set_kv(&format!("assistant_journal_content:{owner}:{run}:p:text"), &json!({"text":"saved output"})).unwrap();
            store.put_module_record("assistant_journal_part", &format!("{owner}:{run}:p"), &json!({"identity":identity})).unwrap();
            store.set_kv(&format!("run_admissions:{owner}:{run}"), &json!([{"identity":identity,"user_text":"saved input"}])).unwrap();
            store.set_kv(&format!("paired_latest:{owner}:phone"), &json!(run)).unwrap();
        }
        store.set_kv("source_submission_req:shared", &json!({"text":"shared request"})).unwrap();
        let task = json!({"parent_session_id":sid, "session_id":"child"});
        store.put_module_record("durable_task", "worker", &task).unwrap();
        store.set_kv("session_draft:child", &json!({"draft_text":"keep on rollback"})).unwrap();
        store.with_conn(|conn| Ok(conn.execute_batch(
            "CREATE TEMP TRIGGER reject_child_delete BEFORE DELETE ON kv WHEN OLD.key='session_draft:child'
             BEGIN SELECT RAISE(ABORT,'injected failure'); END;"
        )?)).unwrap();
        assert!(store.delete_session(sid).is_err());
        assert!(store.get_session(sid).unwrap().is_some());
        assert!(store.get_kv("session_draft:child").unwrap().is_some());
        assert!(store.get_kv(&format!("conversation_tombstone:{sid}")).unwrap().is_none());
        assert_eq!(store.list_module_records::<Value>("durable_task").unwrap().len(), 1);
        store.with_conn(|conn| Ok(conn.execute_batch("DROP TRIGGER reject_child_delete")?)).unwrap();
        store.delete_session(sid).unwrap();
        assert!(store.put_module_record("durable_task", "worker", &task).is_err());
        assert!(store.get_kv("conversation_tombstone:child").unwrap().is_some());
        assert!(store.get_kv(&nested_receipt).unwrap().is_some());

        for key in [format!("run_admissions:{sid}:r1"),format!("assistant_journal_content:{sid}:r1:p:text"),format!("paired_latest:{sid}:phone")] {
            assert!(store.get_kv(&key).unwrap().is_none(), "{key}");
        }
        assert!(store.get_kv("run_admissions:other_sess:r2").unwrap().is_some());
        assert_eq!(store.list_module_records::<Value>("assistant_journal_part").unwrap().len(),1);
        assert!(store.get_kv("source_submission_req:shared").unwrap().is_some());
        assert_eq!(store.latest_event_sequence(&format!("__proj__:{sid}")).unwrap(), 0);
        assert!(store.read_event_range(&format!("__proj__:{sid}"), 0, 10).unwrap().is_empty());
        for (k, _) in &session_kv_entries {
            assert!(store.get_kv(k).unwrap().is_none(), "{k}");
        }
        assert!(store.get_kv("msg_admission:other_sess:m1").unwrap().is_some());
        store.delete_session("other_sess").unwrap();
        assert!(store.get_kv("source_submission_req:shared").unwrap().is_none());
    }

    #[test]
    fn store_error_converts_to_canonical_error() {
        use nola_types::{CanonicalError, ErrorCategory, RecoveryAction};

        let not_found = StoreError::Sqlite(rusqlite::Error::QueryReturnedNoRows);
        let c_nf = CanonicalError::from(&not_found);
        assert_eq!(c_nf.category, ErrorCategory::NotFound);
        assert_eq!(c_nf.default_http_status(), 404);
        assert!(c_nf.debug_detail.is_some());

        let schema = StoreError::IncompatibleSchema("user_version=1".into());
        let c_schema = CanonicalError::from(&schema);
        assert_eq!(c_schema.category, ErrorCategory::Validation);
        assert_eq!(c_schema.recovery_action, RecoveryAction::None);
        assert!(!c_schema.user_message.contains("user_version=1"));
        assert!(c_schema
            .debug_detail
            .as_deref()
            .unwrap()
            .contains("user_version=1"));

        let io_err = StoreError::Io(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "/secret/path/nola.db",
        ));
        let c_io = CanonicalError::from(&io_err);
        assert_eq!(c_io.category, ErrorCategory::Storage);
        assert!(!c_io.user_message.contains("/secret/path"));
        assert!(c_io
            .debug_detail
            .as_deref()
            .unwrap()
            .contains("/secret/path"));
    }

    #[test]
    fn list_kv_prefix_matches_exact_boundaries_and_schema_indexes_exist() {
        let store = Store::open_in_memory().unwrap();
        let keys = [
            "prefi",
            "prefix",
            "prefix:a",
            "prefix:z",
            "prefix;",
            "prefix\u{7f}",
            "prefix\u{7f}sub",
            "prefix\u{80}",
            "prefix\u{ff}",
            "prefix\u{ff}tail",
            "prefix\u{100}",
            "prefiy",
            "中文:1",
            "中\u{6588}:1",
            "\u{10FFFF}a",
        ];
        for (i, k) in keys.iter().enumerate() {
            store.set_kv(k, &json!(i)).unwrap();
        }

        let keys_for = |prefix: &str| -> Vec<String> {
            store
                .list_kv_prefix(prefix)
                .unwrap()
                .into_iter()
                .map(|(k, _)| k)
                .collect()
        };

        assert_eq!(keys_for("prefix:"), vec!["prefix:a", "prefix:z"]);
        assert_eq!(
            keys_for("prefix"),
            vec![
                "prefix",
                "prefix:a",
                "prefix:z",
                "prefix;",
                "prefix\u{7f}",
                "prefix\u{7f}sub",
                "prefix\u{80}",
                "prefix\u{ff}",
                "prefix\u{ff}tail",
                "prefix\u{100}",
            ]
        );
        assert_eq!(keys_for("prefix\u{7f}"), vec!["prefix\u{7f}", "prefix\u{7f}sub"]);
        assert_eq!(keys_for("prefix\u{ff}"), vec!["prefix\u{ff}", "prefix\u{ff}tail"]);
        assert_eq!(keys_for("中文:"), vec!["中文:1"]);
        assert_eq!(keys_for("\u{10FFFF}"), vec!["\u{10FFFF}a"]);
        assert_eq!(keys_for("").len(), keys.len());

        store
            .with_conn(|conn| {
                assert_eq!(
                    read_pragma_u32(conn, "PRAGMA user_version;")?,
                    NOLA_SQLITE_USER_VERSION
                );
                for idx in ["idx_sessions_updated_at", "idx_memory_items_ns_updated"] {
                    let exists: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = ?1)",
                        params![idx],
                        |r| r.get(0),
                    )?;
                    assert!(exists, "expected index {idx} to exist");
                }
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn bilingual_cjk_and_hybrid_memory_search_ranks_accurately() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("mem_cjk.db")).unwrap();
        let ts = now_ms();
        for item in [
            test_memory(
                "m-sec",
                "default",
                "代码审查偏好",
                "进行代码审查时优先指出安全漏洞和并发风险，不要只挑格式问题。",
                &["review", "安全"],
                ts,
                ts,
            ),
            test_memory(
                "m-ui",
                "default",
                "前端主题偏好",
                "界面统一采用暗黑主题，框架使用 React 19 和 Tailwind。",
                &["ui", "暗黑"],
                ts,
                ts,
            ),
            test_memory("m-food", "default", "午餐记录", "今天中午吃了牛肉面。", &[], ts, ts),
        ] {
            store.upsert_memory(&item).unwrap();
        }

        // Natural Chinese query without spaces MUST hit security review preference via CJK bigrams!
        let hits = store
            .search_memory_scored("帮我做一下安全审查", Some(&["default"]), 5)
            .unwrap();
        assert!(!hits.is_empty(), "CJK natural query must recall Chinese memory");
        assert_eq!(hits[0].0.id, "m-sec");
        assert!(hits[0].1 >= 0.25, "expected strong CJK relevance score, got {}", hits[0].1);
        assert!(hits.iter().all(|(m, _)| m.id != "m-food"), "unrelated memory must not match");

        // Mixed Chinese + English query
        let mixed = store
            .search_memory_scored("暗黑模式 React 组件", Some(&["default"]), 5)
            .unwrap();
        assert!(!mixed.is_empty());
        assert_eq!(mixed[0].0.id, "m-ui");

        // Bilingual similarity must detect Chinese near-duplicates (previously 0.0!)
        let sim = bilingual_jaccard(
            "代码审查时优先指出安全漏洞",
            "代码审查优先关注安全漏洞问题",
        );
        assert!(sim >= 0.35, "Chinese near-duplicate Jaccard should be significant, got {sim}");
    }
}

fn is_cjk_char(c: char) -> bool {
    matches!(
        c as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

fn escape_sql_like(raw: &str) -> String {
    raw.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn build_filtered_text_params<S: AsRef<str>>(
    first: String,
    column: &str,
    values: Option<&[S]>,
    trailing_limit: Option<i64>,
) -> (String, usize, Vec<rusqlite::types::Value>) {
    let (clause, filter_params) = build_in_filter_sql(column, values, 2);
    let next_idx = 2 + filter_params.len();
    let mut vals = Vec::with_capacity(1 + filter_params.len() + usize::from(trailing_limit.is_some()));
    vals.push(rusqlite::types::Value::Text(first));
    vals.extend(filter_params);
    if let Some(lim) = trailing_limit {
        vals.push(rusqlite::types::Value::Integer(lim));
    }
    (clause, next_idx, vals)
}

fn build_in_filter_sql<S: AsRef<str>>(
    column: &str,
    values: Option<&[S]>,
    start_param_idx: usize,
) -> (String, Vec<rusqlite::types::Value>) {
    let Some(list) = values.filter(|l| !l.is_empty()) else {
        return (String::new(), Vec::new());
    };
    if list.len() == 1 {
        return (
            format!(" AND {column} = ?{start_param_idx}"),
            vec![rusqlite::types::Value::Text(list[0].as_ref().to_string())],
        );
    }
    let placeholders: Vec<String> = (0..list.len())
        .map(|i| format!("?{}", start_param_idx + i))
        .collect();
    let params = list
        .iter()
        .map(|s| rusqlite::types::Value::Text(s.as_ref().to_string()))
        .collect();
    (
        format!(" AND {column} IN ({})", placeholders.join(", ")),
        params,
    )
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

    let mut ascii_seen = HashSet::new();
    let mut ascii_out = Vec::new();
    let mut cjk_seen = HashSet::new();
    let mut cjk_out = Vec::new();

    let mut cur_ascii = String::new();
    let mut cur_cjk: Vec<char> = Vec::new();

    let flush_ascii = |buf: &mut String, seen: &mut HashSet<String>, out: &mut Vec<String>| {
        if buf.is_empty() {
            return;
        }
        let lower = buf.to_ascii_lowercase();
        buf.clear();
        if lower.len() >= 2 && !ASCII_STOP.contains(&lower.as_str()) && seen.insert(lower.clone()) {
            out.push(lower.clone());
        }
        if lower.contains('_') || lower.contains('-') {
            for part in lower.split(|c| c == '_' || c == '-') {
                if part.len() >= 2
                    && !ASCII_STOP.contains(&part)
                    && seen.insert(part.to_string())
                {
                    out.push(part.to_string());
                }
            }
        }
    };

    let flush_cjk = |run: &mut Vec<char>, seen: &mut HashSet<String>, out: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        if run.len() == 1 {
            let s: String = run.iter().collect();
            if seen.insert(s.clone()) {
                out.push(s);
            }
        } else {
            for win in run.windows(2) {
                let bg: String = win.iter().collect();
                if !CJK_STOP_BIGRAMS.contains(&bg.as_str()) && seen.insert(bg.clone()) {
                    out.push(bg);
                }
            }
        }
        run.clear();
    };

    for ch in text.chars() {
        if is_cjk_char(ch) {
            flush_ascii(&mut cur_ascii, &mut ascii_seen, &mut ascii_out);
            cur_cjk.push(ch);
        } else if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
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
    let to_set = |s: &str| -> HashSet<String> {
        let (asc, cjk) = extract_bilingual_terms(s);
        let mut set = HashSet::with_capacity(asc.len() + cjk.len());
        set.extend(asc);
        set.extend(cjk);
        set
    };
    let sa = to_set(a);
    let sb = to_set(b);
    if sa.is_empty() || sb.is_empty() {
        return 0.0;
    }
    let inter = sa.intersection(&sb).count() as f32;
    let union = sa.union(&sb).count() as f32;
    if union == 0.0 {
        0.0
    } else {
        inter / union
    }
}

fn score_memory_bilingual_overlap(
    item: &MemoryItem,
    raw_query: &str,
    ascii_terms: &[String],
    cjk_terms: &[String],
) -> f64 {
    let title_l = item.title.to_lowercase();
    let content_l = item.content.to_lowercase();
    let tags_l = item.tags.join(" ").to_lowercase();
    let raw_l = raw_query.to_lowercase();

    // Exact phrase containment bonus
    let mut exact_bonus = 0.0;
    if raw_l.chars().count() >= 2 {
        if title_l.contains(&raw_l) {
            exact_bonus = 0.45;
        } else if content_l.contains(&raw_l) {
            exact_bonus = 0.30;
        }
    }

    let total_terms = ascii_terms.len() + cjk_terms.len();
    if total_terms == 0 {
        return exact_bonus;
    }

    let mut matched_weight = 0.0;
    let mut matched_count = 0usize;
    for term in ascii_terms.iter().chain(cjk_terms.iter()) {
        if title_l.contains(term.as_str()) {
            matched_weight += 1.35;
            matched_count += 1;
        } else if tags_l.contains(term.as_str()) {
            matched_weight += 1.15;
            matched_count += 1;
        } else if content_l.contains(term.as_str()) {
            matched_weight += 1.0;
            matched_count += 1;
        }
    }
    if matched_count == 0 {
        return exact_bonus;
    }
    // Use bounded denominator so long natural-language prompts with 10+ tokens still score
    // strongly when 2-4 core topic terms match!
    let denom = (total_terms.min(6) as f64).max(1.0);
    let coverage = (matched_weight / denom).min(1.0);
    // Single weak CJK bigram on a long query gets damped to avoid false positives.
    let confidence_scale = if total_terms >= 4 && matched_count == 1 && exact_bonus == 0.0 {
        0.55
    } else {
        1.0
    };
    ((coverage * 0.85 * confidence_scale) + exact_bonus).min(1.0)
}
