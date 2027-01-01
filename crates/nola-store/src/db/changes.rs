// SPDX-License-Identifier: AGPL-3.0-only
//! Core-owned change feed.
//!
//! Triggers record *which kind* of durable data changed inside the very
//! transaction that changed it, so a commit from any surface (CLI, daemon, Web
//! Host, embedded mobile Core, a background worker or an older Nola binary) is
//! visible to every client. Clients re-read the owning projection for a topic;
//! the feed never carries values, identifiers or credentials.

use nola_types::ChangeTopic;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use super::{Store, StoreError};

/// Changes a client has not observed yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ChangeSet {
    /// Opaque position to send with the next request.
    pub cursor: String,
    /// The position cannot be continued (first read, or a restored database):
    /// every cached projection must be read again.
    pub reset: bool,
    /// On a first read what changed moments ago: the page that asks began to load a little earlier.
    pub topics: Vec<ChangeTopic>,
}

/// A page shows its first content within this time after it began to read.
const RECENT_MS: i64 = 10_000;
const NOW_MS: &str = "CAST((julianday('now') - 2440587.5) * 86400000 AS INTEGER)";

/// Bump when a trigger body changes. Older generations are dropped on open.
const GENERATION: &str = "change_feed_v4_";

/// (table, source expression over the row alias, unchanged-row guard)
const WATCHED: &[(&str, &str, &str)] = &[
    ("sessions", "'sessions'", "NEW.title IS NOT OLD.title OR NEW.workspace_root IS NOT OLD.workspace_root OR NEW.model_connection IS NOT OLD.model_connection OR NEW.model_id IS NOT OLD.model_id OR NEW.updated_at_ms IS NOT OLD.updated_at_ms"),
    ("memory_items", "'memory_items'", "NEW.namespace IS NOT OLD.namespace OR NEW.title IS NOT OLD.title OR NEW.content IS NOT OLD.content OR NEW.tags_json IS NOT OLD.tags_json"),
    ("mcp_servers", "'mcp_servers'", "NEW.json IS NOT OLD.json"),
    // A worker reports every few seconds. That is news only after its last report had expired.
    ("module_records", "'record:' || ROW.kind", "NEW.json IS NOT OLD.json AND (NEW.kind <> 'verify_node'
        OR json_extract(NEW.json, '$.last_heartbeat_ms') - json_extract(OLD.json, '$.last_heartbeat_ms') > json_extract(OLD.json, '$.ttl_ms')
        OR json_remove(NEW.json, '$.last_heartbeat_ms', '$.directory.heartbeat_id') IS NOT json_remove(OLD.json, '$.last_heartbeat_ms', '$.directory.heartbeat_id'))"),
    // Keep the public name of the chat default so a change also invalidates
    // inherited models. Never publish arbitrary suffixes (account/session IDs).
    // Counters that grow while a phone reads have a family of their own: announced as devices they made the phone read again.
    ("kv", "'kv:' || CASE WHEN ROW.key = 'product_setting:chat.default_model' THEN 'chat.default_model'
        WHEN ROW.key IN ('relay:traffic_daily:v1', 'relay:last_seen:v1') THEN 'relay_meter'
        WHEN instr(ROW.key, ':') = 0 THEN ROW.key ELSE substr(ROW.key, 1, instr(ROW.key, ':') - 1) END",
        "NEW.value_json IS NOT OLD.value_json"),
];

fn bump(source: &str) -> String {
    format!(
        "INSERT INTO change_feed (source, revision, changed_at_ms)
         VALUES ({source}, (SELECT COALESCE(MAX(revision), 0) + 1 FROM change_feed), {NOW_MS})
         ON CONFLICT(source) DO UPDATE SET revision = excluded.revision, changed_at_ms = excluded.changed_at_ms;"
    )
}

/// Install the additive feed objects. They are derived data: no user row is
/// read or rewritten, and an earlier 2.x binary keeps working with them present.
pub(super) fn install(conn: &Connection) -> Result<(), StoreError> {
    let expected = (WATCHED.len() * 3) as i64;
    let installed: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_schema WHERE type = 'trigger' AND substr(name, 1, ?1) = ?2",
        params![GENERATION.len() as i64, GENERATION], |row| row.get(0),
    )?;
    if installed == expected {
        return Ok(());
    }
    let stale: Vec<String> = conn
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'trigger' AND name GLOB 'change_feed_v*'")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let names: String = stale.iter().map(|name| {
        // Names come from the fixed generation prefix above, never from user data.
        format!("DROP TRIGGER IF EXISTS \"{}\";", name.replace('"', "\"\""))
    }).collect();
    let triggers: String = WATCHED.iter().flat_map(|(table, source, changed)| {
        [("INSERT", "NEW", String::new()), ("UPDATE", "NEW", format!("WHEN {changed}")), ("DELETE", "OLD", String::new())].map(|(event, row, guard)| {
            let body = bump(&source.replace("ROW", row));
            format!("CREATE TRIGGER IF NOT EXISTS {GENERATION}{table}_{event} AFTER {event} ON {table} {guard} BEGIN {body} END;")
        })
    }).collect();
    let build = || {
        conn.execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS change_feed (source TEXT PRIMARY KEY, revision INTEGER NOT NULL) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS idx_change_feed_revision ON change_feed (revision);
             CREATE TABLE IF NOT EXISTS change_feed_epoch (id INTEGER PRIMARY KEY CHECK (id = 1), epoch TEXT NOT NULL);
             INSERT OR IGNORE INTO change_feed_epoch (id, epoch) VALUES (1, lower(hex(randomblob(8))));",
        )?;
        // Looked up inside the transaction: another Nola may open the same database right now.
        let dated: bool = conn.query_row("SELECT COUNT(*) FROM pragma_table_info('change_feed') WHERE name = 'changed_at_ms'", [], |row| row.get(0))?;
        if !dated { conn.execute_batch("ALTER TABLE change_feed ADD COLUMN changed_at_ms INTEGER NOT NULL DEFAULT 0;")?; }
        conn.execute_batch(&format!("{names}{triggers}COMMIT;"))
    };
    if let Err(error) = build() {
        let _ = conn.execute_batch("ROLLBACK;");
        return Err(error.into());
    }
    Ok(())
}

impl Store {
    /// Topics committed after `cursor`. A missing, foreign or future cursor resets.
    pub fn changes_since(&self, cursor: Option<&str>) -> Result<ChangeSet, StoreError> {
        self.with_read_conn(|conn| {
            // One snapshot: the head must cover exactly the rows that were read.
            let tx = conn.transaction()?;
            let epoch: Option<String> = tx
                .query_row("SELECT epoch FROM change_feed_epoch WHERE id = 1", [], |row| row.get(0))
                .optional()?;
            let epoch = epoch.unwrap_or_default();
            let head: i64 = tx.query_row("SELECT COALESCE(MAX(revision), 0) FROM change_feed", [], |row| row.get(0))?;
            let after = cursor
                .and_then(|raw| raw.rsplit_once('.'))
                .filter(|(owner, _)| *owner == epoch)
                .and_then(|(_, seq)| seq.parse::<i64>().ok())
                .filter(|seq| (0..=head).contains(seq));
            let mut topics = std::collections::BTreeSet::new();
            if after.is_none_or(|after| after < head) {
                let (which, than) = after.map_or((format!("ABS({NOW_MS} - changed_at_ms) < ?1"), RECENT_MS), |after| ("revision > ?1".into(), after));
                let mut stmt = tx.prepare_cached(&format!("SELECT source FROM change_feed WHERE {which}"))?;
                let mut rows = stmt.query(params![than])?;
                while let Some(row) = rows.next()? {
                    topics.extend(ChangeTopic::for_source(&row.get::<_, String>(0)?));
                }
            }
            Ok(ChangeSet { cursor: format!("{epoch}.{head}"), reset: after.is_none(), topics: topics.into_iter().collect() })
        })
    }
}
