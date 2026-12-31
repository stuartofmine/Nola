// SPDX-License-Identifier: AGPL-3.0-only
//! Scoped reads of v2 conversation attachments. The composite key is only a
//! lookup hint because both components may contain a colon.
use super::*;
use std::borrow::Cow;

const RESOURCE: &str = "conversation_resource";
const SUPERSEDED: &str = "superseded_conversation_resource";

fn owns(record: &Value, owner: &str, resource: &str) -> bool {
    let field = |keys: &[&str]| keys.iter().find_map(|k| record[*k].as_str());
    field(&["conversation_id", "conversationId"])
        .is_some_and(|v| nola_types::same_session_id(v, owner))
        && field(&["resource_id", "resourceId", "id"]) == Some(resource)
}

// Only live questions establish ownership. The caller may be looking at the
// prefix just copied to a branch, or at a conversation after a rewind.
fn visit_question_files(
    conn: &Connection,
    owner: &str,
    mut visit: impl FnMut(i64, &str, &str) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let mut stmt = conn.prepare_cached(
        r#"SELECT e.seq, json_extract(a.value,'$.resourceId'), json_extract(a.value,'$.sha256')
           FROM events e, json_each(e.payload_json, '$.attachments') a
           WHERE e.scope = ?1 AND e.kind IN ('chat_user','user_message')
             AND instr(e.payload_json, '"resourceId"') AND json_valid(e.payload_json)
             AND a.type = 'object' AND typeof(a.key) = 'integer'
           ORDER BY e.seq DESC, a.key ASC"#,
    )?;
    let mut rows = stmt.query([owner])?;
    while let Some(row) = rows.next()? {
        if let (Ok(id), Ok(digest)) = (row.get_ref(1)?.as_str(), row.get_ref(2)?.as_str()) {
            if nola_types::is_question_resource_id(id) {
                visit(row.get(0)?, id, digest)?;
            }
        }
    }
    Ok(())
}

pub(super) fn branch_question_files(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    copy: &str,
) -> Result<(), StoreError> {
    let source_tx = StoreTx { tx };
    let mut seen = HashSet::new();
    visit_question_files(tx, copy, |_, id, digest| {
        if !seen.insert(id.to_owned()) {
            return Ok(());
        }
        let Some((key, record)) = source_tx.owned_resource_metadata(source, id)? else {
            return Ok(());
        };
        if record["sha256"].as_str() != Some(digest) {
            return Err(StoreError::Conflict("invalid_resource".into()));
        }
        // Retain the stable ID and timestamp, but give each branch its own
        // copy. Deleting the parent must never invalidate the child's URL.
        tx.execute(
            "INSERT INTO module_records(kind,id,json,updated_at_ms)
             SELECT kind,?3,json_set(json,'$.conversation_id',?4,'$.conversationId',?4),updated_at_ms
             FROM module_records WHERE kind=?1 AND id=?2",
            params![RESOURCE, key, format!("{copy}:{id}"), copy],
        )?;
        Ok(())
    })
}

// An edit archives its old questions. Keep their originals under the same
// retention policy, outside the live list and download namespace. A resource
// uploaded independently is never a candidate just because its name matches.
pub(super) fn archive_question_files(
    tx: &rusqlite::Transaction<'_>,
    owner: &str,
    from: i64,
    replacement: &Value,
) -> Result<(), StoreError> {
    let mut removed = HashMap::new();
    // Newest first, so references in the retained prefix win.
    visit_question_files(tx, owner, |seq, id, digest| {
        if seq >= from {
            removed.insert(id.to_owned(), digest.to_owned());
        } else {
            removed.remove(id);
        }
        Ok(())
    })?;
    if let Some(files) = replacement["attachments"].as_array() {
        for file in files {
            if let Some(id) = file["resourceId"].as_str() {
                if removed
                    .get(id)
                    .is_some_and(|digest| file["sha256"] == *digest)
                {
                    removed.remove(id);
                }
            }
        }
    }
    let store = StoreTx { tx };
    for (id, digest) in removed {
        let Some((key, record)) = store.owned_resource_metadata(owner, &id)? else {
            continue;
        };
        if record["sha256"] == digest {
            tx.execute(
                "UPDATE module_records SET kind=?1 WHERE kind=?2 AND id=?3",
                params![SUPERSEDED, RESOURCE, key],
            )?;
        }
    }
    Ok(())
}

// The resource list is newest first, but a question's documents are written
// one by one and edits can reuse their original IDs. Assign same-name slots
// within each question using the live attachment array as the authority.
fn order_question_documents(
    conn: &Connection,
    owner: &str,
    resources: &mut [Value],
) -> Result<(), StoreError> {
    let mut names = HashMap::new();
    let mut slots = HashMap::new();
    for (index, resource) in resources.iter().enumerate() {
        let (Some(id), Some(name)) = (
            resource["resourceId"].as_str(),
            resource["displayName"].as_str(),
        ) else {
            continue;
        };
        if nola_types::is_question_resource_id(id) {
            let group = *names.entry(name).or_insert(index);
            slots.insert(id, (group, index));
        }
    }
    if slots.len() == names.len() {
        return Ok(());
    }
    let mut groups = HashMap::<(i64, usize), Vec<usize>>::new();
    visit_question_files(conn, owner, |seq, id, _| {
        if let Some((group, slot)) = slots.remove(id) {
            groups.entry((seq, group)).or_default().push(slot);
        }
        Ok(())
    })?;
    for mut positions in groups.into_values() {
        if positions.is_sorted() {
            continue;
        }
        let documents: Vec<_> = positions.iter().map(|&i| resources[i].take()).collect();
        positions.sort_unstable();
        for (index, document) in positions.into_iter().zip(documents) {
            resources[index] = document;
        }
    }
    Ok(())
}

// Borrow the payload for the lifetime of the SQLite row. Metadata checks,
// branching and range reads must not allocate another copy of the whole file.
#[derive(Deserialize)]
struct Encoded<'a>(#[serde(borrow)] Cow<'a, str>);

#[derive(Deserialize)]
struct ResourceRow<'a> {
    #[serde(borrow)]
    data_base64: Option<Encoded<'a>>,
    #[serde(flatten)]
    metadata: Value,
}

impl StoreTx<'_> {
    fn with_owned_resource<T>(
        &self,
        owner: &str,
        resource: &str,
        read: impl FnOnce(String, Value, Option<Cow<'_, str>>) -> T,
    ) -> Result<Option<T>, StoreError> {
        let key = format!("{owner}:{resource}");
        // Exact index probe first. Older Apple sessions may have written
        // another UUID spelling, but the resource ID itself is case-sensitive.
        for exact in [true, false] {
            if !exact && !nola_types::is_session_uuid(owner) {
                break;
            }
            let mut stmt = self.tx.prepare_cached(if exact {
                "SELECT id, json FROM module_records WHERE kind=?1 AND id=?2"
            } else {
                "SELECT id, json FROM module_records WHERE kind=?1 AND id=?2 COLLATE NOCASE"
            })?;
            let mut rows = stmt.query(params![RESOURCE, key])?;
            while let Some(row) = rows.next()? {
                let raw = row.get_ref(1)?;
                let text = raw.as_str().map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(1, raw.data_type(), Box::new(e))
                })?;
                let entry: ResourceRow<'_> = serde_json::from_str(text)?;
                if owns(&entry.metadata, owner, resource) {
                    return Ok(Some(read(
                        row.get(0)?,
                        entry.metadata,
                        entry.data_base64.map(|data| data.0),
                    )));
                }
                if exact {
                    return Err(StoreError::Conflict(
                        "Resource belongs to a different conversation".into(),
                    ));
                }
            }
        }
        Ok(None)
    }

    fn owned_resource_metadata(
        &self,
        owner: &str,
        resource: &str,
    ) -> Result<Option<(String, Value)>, StoreError> {
        self.with_owned_resource(owner, resource, |key, fields, _| (key, fields))
    }

    pub fn put_conversation_resource(
        &self,
        owner: &str,
        resource: &str,
        record: &Value,
    ) -> Result<(), StoreError> {
        if !owns(record, owner, resource) || self.conversation_deleted(owner)? {
            return Err(StoreError::Conflict(
                "Invalid conversation resource owner".into(),
            ));
        }
        let current = self.owned_resource_metadata(owner, resource)?;
        let key = current
            .as_ref()
            .map_or_else(|| format!("{owner}:{resource}"), |row| row.0.clone());
        if nola_types::is_question_resource_id(resource) {
            // An upload may update an independent resource. It may never
            // change a past question or reuse a retired download URL.
            if let Some((stored_key, _)) = &current {
                let stored_owner = stored_key.rsplit_once(':').map_or(owner, |(id, _)| id);
                visit_question_files(self.tx, stored_owner, |_, id, _| {
                    if id == resource {
                        return Err(StoreError::Conflict("invalid_resource".into()));
                    }
                    Ok(())
                })?;
            }
            // As in reads, allow UUID spelling variants for the owner only.
            let collation = if nola_types::is_session_uuid(owner) {
                "NOCASE"
            } else {
                "BINARY"
            };
            let reserved = format!(
                "SELECT EXISTS(SELECT 1 FROM module_records WHERE kind=?1
                AND id=?2 COLLATE {collation} AND substr(id, -length(?3))=?3)"
            );
            if self
                .tx
                .query_row(&reserved, params![SUPERSEDED, key, resource], |row| {
                    row.get::<_, bool>(0)
                })?
            {
                return Err(StoreError::Conflict("invalid_resource".into()));
            }
        }
        self.put_module_record(RESOURCE, &key, record)
    }
}

impl Store {
    /// Read a scoped record without cloning its Base64 body. The callback
    /// runs inside the read snapshot and must not perform I/O.
    pub fn with_conversation_resource<T>(
        &self,
        owner: &str,
        resource: &str,
        read: impl FnOnce(Value, Option<Cow<'_, str>>) -> T,
    ) -> Result<Option<T>, StoreError> {
        self.with_read_snapshot(|view| {
            if view.0.conversation_deleted(owner)? {
                return Ok(None);
            }
            view.0
                .with_owned_resource(owner, resource, |_, meta, data| read(meta, data))
        })
    }

    pub fn conversation_resource(
        &self,
        owner: Option<&str>,
        resource: &str,
    ) -> Result<Option<Value>, StoreError> {
        if let Some(owner) = owner {
            return self.with_conversation_resource(owner, resource, |mut file, data| {
                if let Some(data) = data {
                    file["data_base64"] = Value::String(data.into_owned());
                }
                file
            });
        }
        // The published unscoped daemon command returns the most recent match.
        self.with_read_conn(|conn| query_json_opt(conn,
            "SELECT json FROM module_records WHERE kind=?1 AND json_valid(json)
             AND coalesce(json_extract(json,'$.resource_id'),json_extract(json,'$.resourceId'),json_extract(json,'$.id'))=?2
             ORDER BY updated_at_ms DESC, id LIMIT 1",
            params![RESOURCE, resource]))
    }

    pub fn conversation_resource_list(
        &self,
        owner: Option<&str>,
        include_data: bool,
    ) -> Result<Vec<Value>, StoreError> {
        self.with_read_snapshot(|view| {
            let conn = view.0.tx;
            let columns = if include_data { "json" } else {
                "json_remove(json,'$.data_base64','$.dataBase64','$.content_base64','$.base64','$.dataUrl','$.data_url','$.data')"
            };
            let base = format!("SELECT id, {columns} FROM module_records WHERE kind=?1");
            let order = "ORDER BY updated_at_ms DESC, id";
            let rows = if let Some(owner) = owner {
                let collation = if nola_types::is_session_uuid(owner) { "NOCASE" } else { "BINARY" };
                let sql = format!("{base} AND id >= ?2 COLLATE {collation} AND id < ?3 COLLATE {collation}
                    AND json_valid(json) AND coalesce(json_extract(json,'$.conversation_id'),
                        json_extract(json,'$.conversationId')) = ?4 COLLATE {collation} {order}");
                query_vec(conn, &sql, params![RESOURCE, format!("{owner}:"), format!("{owner};"), owner], row_to_string_pair)?
            } else {
                query_vec(conn, &format!("{base} AND json_valid(json) {order}"), [RESOURCE], row_to_string_pair)?
            };
            let mut resources = decode_module_records(RESOURCE, rows);
            if let Some(owner) = owner {
                order_question_documents(conn, owner, &mut resources)?;
            }
            Ok(resources)
        })
    }

    /// Walk matching events one at a time. The callback can stop at the first
    /// hit without retaining a transcript or truncating at a page boundary.
    pub fn visit_asset_events<T>(
        &self,
        scope: &str,
        newest_first: bool,
        mut visit: impl FnMut(StoredEvent) -> Option<T>,
    ) -> Result<Option<T>, StoreError> {
        self.with_read_conn(|conn| {
            let order = if newest_first { "DESC" } else { "ASC" };
            let mut stmt = conn.prepare_cached(&format!(
                r#"
                SELECT {EVENT_COLS} FROM events WHERE scope=?1 AND (
                    instr(payload_json, '"attachments"') OR instr(payload_json, '"resource"') OR
                    instr(payload_json, '"output_artifacts"') OR instr(payload_json, '"effects"') OR
                    instr(payload_json, '"images"') OR
                    (kind IN ('tool_finished','file_modified') AND instr(payload_json, '"path"'))
                ) ORDER BY seq {order}"#
            ))?;
            let mut rows = stmt.query([scope])?;
            while let Some(row) = rows.next()? {
                if let Some(value) = visit(decode_event(row)?) {
                    return Ok(Some(value));
                }
            }
            Ok(None)
        })
    }

    pub fn find_journal_attachment<T>(
        &self,
        owner: &str,
        mut visit: impl FnMut(&Value) -> Option<T>,
    ) -> Result<Option<T>, StoreError> {
        self.with_read_conn(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT json FROM module_records WHERE kind='assistant_journal_part'
                 AND id>=?1 AND id<?2 AND json_valid(json) AND json_extract(json,'$.metadata.kind')='attachment'
                 AND coalesce(json_extract(json,'$.identity.conversation_id'),
                     json_extract(json,'$.header.identity.conversation_id'))=?3
                 ORDER BY updated_at_ms DESC, id"
            )?;
            let mut rows = stmt.query(params![format!("{owner}:"), format!("{owner};"), owner])?;
            while let Some(row) = rows.next()? {
                let part = serde_json::from_str(&row.get::<_, String>(0)?)?;
                if let Some(value) = visit(&part) { return Ok(Some(value)); }
            }
            Ok(None)
        })
    }
}

pub(super) fn delete_conversation_resources(
    tx: &rusqlite::Transaction<'_>,
    owner: &str,
) -> Result<(), StoreError> {
    let collation = if nola_types::is_session_uuid(owner) {
        "NOCASE"
    } else {
        "BINARY"
    };
    tx.execute(&format!(
        "DELETE FROM module_records WHERE kind IN (?1,?5) AND id >= ?2 COLLATE {collation} AND id < ?3 COLLATE {collation}
         AND json_valid(json) AND coalesce(json_extract(json,'$.conversation_id'),
             json_extract(json,'$.conversationId'))=?4 COLLATE {collation}"),
        params![RESOURCE, format!("{owner}:"), format!("{owner};"), owner, SUPERSEDED])?;
    tx.execute(
        "DELETE FROM kv WHERE key=?1",
        [format!("conv_resources:{owner}")],
    )?;
    Ok(())
}
