// SPDX-License-Identifier: AGPL-3.0-only
//! Scoped reads of v2 conversation attachments. The composite key is only a
//! lookup hint because both components may contain a colon.
use super::*;

const RESOURCE: &str = "conversation_resource";

fn owns(record: &Value, owner: &str, resource: &str) -> bool {
    let field = |keys: &[&str]| keys.iter().find_map(|k| record[*k].as_str());
    field(&["conversation_id", "conversationId"])
        .is_some_and(|v| nola_types::same_session_id(v, owner))
        && field(&["resource_id", "resourceId", "id"]) == Some(resource)
}

impl StoreTx<'_> {
    fn owned_resource(
        &self,
        owner: &str,
        resource: &str,
    ) -> Result<Option<(String, Value)>, StoreError> {
        let key = format!("{owner}:{resource}");
        if let Some(record) = self.get_module_record::<Value>(RESOURCE, &key)? {
            if !owns(&record, owner, resource) {
                return Err(StoreError::Conflict(
                    "Resource belongs to a different conversation".into(),
                ));
            }
            return Ok(Some((key, record)));
        }
        if !nola_types::is_session_uuid(owner) {
            return Ok(None);
        }
        // Older Apple sessions may have written an alternate UUID spelling.
        let mut stmt = self.tx.prepare_cached(
            "SELECT id, json FROM module_records WHERE kind=?1 AND id=?2 COLLATE NOCASE",
        )?;
        let mut rows = stmt.query(params![RESOURCE, key])?;
        while let Some(row) = rows.next()? {
            let record = serde_json::from_str(&row.get::<_, String>(1)?)?;
            if owns(&record, owner, resource) {
                return Ok(Some((row.get(0)?, record)));
            }
        }
        Ok(None)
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
        let key = self
            .owned_resource(owner, resource)?
            .map(|row| row.0)
            .unwrap_or_else(|| format!("{owner}:{resource}"));
        self.put_module_record(RESOURCE, &key, record)
    }

    pub fn delete_conversation_resource(
        &self,
        owner: &str,
        resource: &str,
    ) -> Result<bool, StoreError> {
        match self.owned_resource(owner, resource)? {
            Some((key, _)) => self.delete_module_record(RESOURCE, &key),
            None => Ok(false),
        }
    }
}

impl Store {
    pub fn conversation_resource(
        &self,
        owner: Option<&str>,
        resource: &str,
    ) -> Result<Option<Value>, StoreError> {
        if let Some(owner) = owner {
            return self.with_read_snapshot(|view| {
                if view.0.conversation_deleted(owner)? {
                    return Ok(None);
                }
                Ok(view.0.owned_resource(owner, resource)?.map(|row| row.1))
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
        self.with_read_conn(|conn| {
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
            Ok(decode_module_records(RESOURCE, rows))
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
        "DELETE FROM module_records WHERE kind=?1 AND id >= ?2 COLLATE {collation} AND id < ?3 COLLATE {collation}
         AND json_valid(json) AND coalesce(json_extract(json,'$.conversation_id'),
             json_extract(json,'$.conversationId'))=?4 COLLATE {collation}"),
        params![RESOURCE, format!("{owner}:"), format!("{owner};"), owner])?;
    tx.execute(
        "DELETE FROM kv WHERE key=?1",
        [format!("conv_resources:{owner}")],
    )?;
    Ok(())
}
