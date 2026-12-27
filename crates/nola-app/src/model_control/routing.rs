// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative conversation-level model selection & local runtime resolution
//! shared across WebHost SSE, Daemon, and CLI.

use nola_modules::LocalModelProcessManager;
use nola_store::Store;
use serde_json::Value;

use crate::config::{
    resolve_requested_model_selection, AppliedConfig, ConnectionConfig, DefaultModelSelection,
};
use crate::json_args::JsonValueExt;
use crate::model_control::local::apply_local_parameters_to_model_entry;

fn local_limits(params: Option<&Value>, runtime: Option<&Value>) -> (Option<usize>, Option<usize>) {
    let ctx = params
        .and_then(|p| {
            p.get("contextTokens")
                .or_else(|| p.get("maxContextLength"))
                .or_else(|| p.get("context_window"))
        })
        .or_else(|| runtime.and_then(|rt| rt.get("context_window")))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n >= 512);
    let compact = params
        .and_then(|p| {
            p.get("compactThresholdTokens")
                .or_else(|| p.get("compact_threshold_tokens"))
        })
        .or_else(|| runtime.and_then(|rt| rt.get("compact_threshold_tokens")))
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n >= 1_024);
    (ctx, compact)
}

/// Resolve the source and model together before deciding which backend owns the turn.
pub(crate) fn conversation_selection<'a>(
    session: Option<&'a nola_types::Session>,
    body: &'a Value,
) -> (Option<&'a str>, Option<&'a str>) {
    let intent = body.val_any(&["model_intent", "modelIntent"]);
    let source = body
        .str_any(&["selectedModelSource", "modelSource", "model_source"])
        .or_else(|| intent?.str_any(&["source", "connection_id", "model_source"]))
        .map(str::trim);
    let model = body
        .str_any(&["modelId", "selectedModelId", "model_id"])
        .or_else(|| {
            intent?
                .as_str()
                .or_else(|| intent?.str_any(&["profile_id", "model_id", "modelId"]))
        })
        .map(str::trim);
    if matches!(model, Some("automatic" | "inherit"))
        || (source == Some("") && model.unwrap_or("").is_empty())
    {
        return (None, None);
    }
    let saved = session.filter(|_| source.is_none());
    (
        source
            .or_else(|| saved?.model_connection.as_deref())
            .filter(|s| !s.is_empty()),
        model
            .filter(|s| !s.is_empty())
            .or_else(|| saved?.model_id.as_deref()),
    )
}

/// Apply per-conversation or per-request model override (including `model_intent`,
/// running `local` / `local:*`, and user-created remote profile UUIDs in KV `web_model_profiles`).
/// Fails closed with `Err("local_model_not_running")` when a local model is explicitly
/// requested but not running — never silently falling back to a cloud API model.
pub fn apply_conversation_model_selection(
    store: &Store,
    cfg: &mut AppliedConfig,
    sess: Option<&nola_types::Session>,
    body: &Value,
) -> Result<(), String> {
    let (source, model) = conversation_selection(sess, body);
    let local = source
        .and_then(|s| s.strip_prefix("local:"))
        .or_else(|| model.and_then(|m| m.strip_prefix("local:")));
    let local_id = if source == Some("local") || local.is_some() {
        local.or(model)
    } else {
        let Some(mid) = model else { return Ok(()) };
        let scoped = source
            .and_then(|id| cfg.connection(id))
            .filter(|c| c.models.iter().any(|m| m.id == mid))
            .map(|c| (c.id.clone(), mid.to_owned()));
        let Some((connection, model)) =
            scoped.or_else(|| resolve_requested_model_selection(store, cfg, mid))
        else {
            return Ok(());
        };
        if !connection.starts_with("local:") {
            cfg.llm.default_model = Some(DefaultModelSelection { connection, model });
            return Ok(());
        }
        return select_local(store, cfg, connection.strip_prefix("local:"));
    };
    select_local(store, cfg, local_id)
}

fn select_local(store: &Store, cfg: &mut AppliedConfig, id: Option<&str>) -> Result<(), String> {
    let conn = local_connection(store, cfg, id)?;
    cfg.llm.default_model = Some(DefaultModelSelection {
        connection: conn.id.clone(),
        model: conn.models[0].id.clone(),
    });
    if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn.id) {
        *existing = conn;
    } else {
        cfg.llm.connections.push(conn);
    }
    Ok(())
}

pub(crate) fn local_connection(
    store: &Store,
    cfg: &AppliedConfig,
    wanted: Option<&str>,
) -> Result<ConnectionConfig, String> {
    let running = LocalModelProcessManager::global().list_running_models();
    let rt = match wanted {
        Some(id) => running
            .iter()
            .find(|r| r.str_any(&["id"]) == Some(id))
            .or_else(|| running.iter().find(|r| r.str_any(&["model"]) == Some(id))),
        None => running.first(),
    }
    .ok_or("local_model_not_running")?;
    let id = rt.str_non_empty(&["id"]).ok_or("local_model_not_running")?;
    let endpoint = rt
        .str_non_empty(&["endpoint"])
        .ok_or("local_model_not_running")?;
    let rec = store
        .get_module_record::<Value>("local_model", id)
        .map_err(|e| e.to_string())?;
    let params = rec.as_ref().and_then(|r| r.get("parameters"));
    let (context, compact) = local_limits(params, Some(rt));
    let connection = format!("local:{id}");
    let mut entry = cfg
        .connection(&connection)
        .and_then(|c| c.models.first())
        .cloned()
        .unwrap_or_default();
    entry.id = rt
        .str_non_empty(&["model"])
        .or_else(|| (!entry.id.is_empty()).then_some(entry.id.as_str()))
        .or_else(|| rec.as_ref()?.str_non_empty(&["name"]))
        .unwrap_or(id)
        .to_owned();
    entry.context_window = context.or(entry.context_window);
    entry.compact_threshold_tokens = compact.or(entry.compact_threshold_tokens);
    apply_local_parameters_to_model_entry(&mut entry, params);
    Ok(ConnectionConfig {
        id: connection,
        endpoint: format!("{}/v1", endpoint.trim_end_matches('/')),
        protocol: Some("chat_completions".into()),
        provider: Some("local".into()),
        models: vec![entry],
        ..Default::default()
    })
}
