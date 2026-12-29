// SPDX-License-Identifier: AGPL-3.0-only
//! Shared MCP editor and revision checks for native and HTTP commands.
use crate::json_args::{pick_str_non_empty, JsonValueExt, StorageErrExt};
use nola_modules::{
    local_models_plugins::{parse_mcp_fields, plugin_mcp_servers},
    ModulesSuite,
};
use nola_store::{db::McpRecord, Store};
use nola_types::new_id;
use serde_json::{json, Value};

pub(crate) fn parse_mcp_record(
    payload: &Value,
    path_id: Option<&str>,
) -> Result<McpRecord, (&'static str, String)> {
    let input = payload
        .val_any(&["input", "server", "config", "record"])
        .unwrap_or(payload);
    let invalid = ("invalid_argument", "invalid MCP configuration".to_string());
    let mut merged = match input
        .get("configuration_json")
        .or_else(|| payload.get("configuration_json"))
    {
        Some(Value::String(raw)) => serde_json::from_str::<serde_json::Map<String, Value>>(raw)
            .map_err(|_| invalid.clone())?,
        Some(Value::Object(obj)) => obj.clone(),
        None => Default::default(),
        _ => return Err(invalid),
    };
    merged.extend(input.as_object().ok_or(invalid)?.clone());
    let id = path_id
        .or_else(|| pick_str_non_empty(&[input, payload], &["id", "server_id"]))
        .or_else(|| merged.str_non_empty(&["id", "server_id"]))
        .map(str::to_owned)
        .unwrap_or_else(new_id);
    let name = merged
        .str_non_empty(&["display_name", "name"])
        .unwrap_or(&id)
        .to_owned();
    for key in [
        "server_id",
        "display_name",
        "configuration_json",
        "type",
        "revision",
        "expected_revision",
        "created_at_ms",
        "updated_at_ms",
        "deleted_at_ms",
    ] {
        merged.remove(key);
    }
    let row = parse_mcp_fields(merged, id, name).map_err(|e| ("invalid_argument", e))?;
    let given = |field: &Option<String>| field.as_deref().is_some_and(|text| !text.trim().is_empty());
    if !given(&row.config.command) && !given(&row.config.url) {
        return Err(("invalid_argument", "an MCP server needs a command or an address".into()));
    }
    Ok(row)
}

pub(crate) fn mcp_snapshot(row: &McpRecord) -> Value {
    let cfg = &row.config;
    let mut snapshot = json!(cfg);
    let mut editor = row.extras.clone();
    editor.extend(snapshot.as_object().expect("MCP config object").clone());
    editor.insert("endpoint".into(), json!(cfg.url));
    editor.entry("description").or_insert(json!(""));
    snapshot["configuration_json"] = json!(Value::Object(editor).to_string());
    snapshot["display_name"] = json!(cfg.name);
    snapshot["revision"] = json!(row.revision);
    snapshot["updated_at_ms"] = json!(row.revision);
    snapshot["created_at_ms"] = json!(row.created_at_ms);
    snapshot["deleted_at_ms"] = Value::Null;
    snapshot
}

pub(crate) fn mutate(
    store: &Store,
    suite: &ModulesSuite,
    op: &str,
    payload: &Value,
    path_id: Option<&str>,
    expected: Option<u64>,
) -> Result<Value, (&'static str, String)> {
    let mut row = if matches!(op, "delete" | "delete_checked") {
        None
    } else {
        Some(parse_mcp_record(payload, path_id)?)
    };
    let id = row
        .as_ref()
        .map(|r| r.config.id.as_str())
        .or(path_id)
        .ok_or(("invalid_argument", "missing 'id'".into()))?
        .to_owned();
    if let Some((owner, _)) = id.strip_prefix("plugin:").and_then(|s| s.split_once(':')) {
        if nola_modules::local_models_plugins::bundle::Bundle::load(store, owner).is_ok() {
            return Err(("mcp_identity_conflict", format!("plugin:{owner}")));
        }
    }
    let plugin = plugin_mcp_servers(store, &suite.workspace_root)
        .storage_err()?
        .any(|cfg| cfg.id == id);
    store
        .with_write_tx(|tx| {
            let current = tx.mcp_record(&id)?;
            let exists = current.is_some() || plugin;
            let deleted = current.is_none() && tx.mcp_deleted(&id)?;
            if (op == "create" && exists) || (deleted && row.is_some()) {
                return Ok(Err((
                    "mcp_identity_conflict",
                    format!("MCP server '{id}' exists or was deleted"),
                )));
            }
            if !exists && !matches!(op, "create" | "upsert") {
                return Ok(if op == "delete" {
                    Ok(json!(false))
                } else {
                    Err(("not_found", format!("MCP server '{id}' not found")))
                });
            }
            let revision = current
                .as_ref()
                .map_or(u64::from(plugin), |r| r.revision as u64);
            if expected.is_some_and(|v| v != revision) {
                return Ok(Err((
                    "mcp_revision_conflict",
                    format!("MCP server '{id}' has revision {revision}"),
                )));
            }
            let Some(next) = row.as_mut() else {
                return Ok(Ok(json!(tx.delete_mcp_server(&id)?)));
            };
            if let Some(old) = current {
                next.created_at_ms = old.created_at_ms;
            }
            tx.save_mcp(next)?;
            let mut result = mcp_snapshot(next);
            result["server"] = result.clone();
            result["ok"] = json!(true);
            result["__committed_revision"] = json!(next.revision);
            Ok(Ok(result))
        })
        .storage_err()?
}
