// SPDX-License-Identifier: Apache-2.0
//! Authoritative conversation-level model selection & local runtime resolution
//! shared across WebHost SSE, Daemon, and CLI.

use nola_modules::LocalModelProcessManager;
use nola_store::Store;
use serde_json::Value;

use crate::config::{
    resolve_requested_model_selection, AppliedConfig, ConnectionConfig, DefaultModelSelection,
    ModelEntry,
};
use crate::json_args::JsonValueExt;
use crate::model_control::local::apply_local_parameters_to_model_entry;

pub fn read_local_model_limits(
    store: &Store,
    local_id: &str,
    runtime: Option<&Value>,
) -> (Option<usize>, Option<usize>) {
    let rec = store
        .get_module_record::<Value>("local_model", local_id)
        .ok()
        .flatten();
    let params = rec.as_ref().and_then(|r| r.get("parameters"));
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
        .and_then(|v| v.as_u64())
        .map(|n| n as usize)
        .filter(|&n| n >= 1_024);
    (ctx, compact)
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
    let model_intent_val = body.val_any(&["model_intent", "modelIntent"]);
    let intent_source = model_intent_val.and_then(|mi| {
        mi.str_non_empty(&["source", "connection_id", "model_source"])
            .map(ToString::to_string)
    });
    let intent_model = model_intent_val.and_then(|mi| {
        mi.as_str()
            .or_else(|| mi.str_any(&["profile_id", "model_id", "modelId"]))
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "automatic" && *s != "inherit")
            .map(ToString::to_string)
    });
    let explicit_source_field =
        body.str_any(&["selectedModelSource", "modelSource", "model_source"]);
    let override_source = match explicit_source_field {
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) => Some(raw.trim().to_string()),
        None => intent_source.or_else(|| sess.and_then(|s| s.model_connection.clone())),
    };
    let override_model = body
        .str_any(&["modelId", "selectedModelId", "model_id"])
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(intent_model)
        .or_else(|| sess.and_then(|s| s.model_id.clone()));

    if override_source.as_deref() == Some("local")
        || override_source
            .as_deref()
            .is_some_and(|s| s.starts_with("local:"))
    {
        let running = LocalModelProcessManager::global().list_running_models();
        let wanted_id = override_source
            .as_deref()
            .and_then(|s| s.strip_prefix("local:"))
            .or(override_model.as_deref());
        let active_local = match wanted_id {
            Some(wid) => running.iter().find(|r| r.str_any(&["id"]) == Some(wid)),
            None => running.first(),
        };
        let Some(rt) = active_local else {
            return Err("local_model_not_running".to_string());
        };
        let Some(ep) = rt.str_any(&["endpoint"]) else {
            return Err("local_model_not_running".to_string());
        };
        let local_id = rt.str_or(&["id"], "local-model").to_string();
        let (local_ctx, local_compact) = read_local_model_limits(store, &local_id, Some(rt));
        let local_rec = store
            .get_module_record::<Value>("local_model", &local_id)
            .ok()
            .flatten();
        let saved_params = local_rec.as_ref().and_then(|r| r.get("parameters"));
        let conn_id = format!("local:{local_id}");
        let model_name = cfg
            .llm
            .connections
            .iter()
            .find(|c| c.id == conn_id)
            .and_then(|c| c.models.first().map(|m| m.id.clone()))
            .or_else(|| {
                rt.str_any(&["model"])
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            })
            .or_else(|| {
                local_rec
                    .as_ref()
                    .and_then(|r| r.str_any(&["name"]))
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            })
            .or_else(|| override_model.clone())
            .unwrap_or_else(|| local_id.clone());
        let v1_ep = format!("{}/v1", ep.trim_end_matches('/'));
        if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
            existing.endpoint = v1_ep;
            if let Some(m) = existing.models.iter_mut().find(|m| m.id == model_name) {
                if let Some(ctx) = local_ctx {
                    m.context_window = Some(ctx);
                }
                if let Some(compact) = local_compact {
                    m.compact_threshold_tokens = Some(compact);
                }
                apply_local_parameters_to_model_entry(m, saved_params);
            } else {
                let mut entry = ModelEntry {
                    id: model_name.clone(),
                    context_window: local_ctx,
                    compact_threshold_tokens: local_compact,
                    max_output_tokens: None,
                    temperature: None,
                    top_p: None,
                    top_k: None,
                    reasoning_effort: None,
                    capabilities: None,
                };
                apply_local_parameters_to_model_entry(&mut entry, saved_params);
                existing.models.push(entry);
            }
        } else {
            let mut entry = ModelEntry {
                id: model_name.clone(),
                context_window: local_ctx,
                compact_threshold_tokens: local_compact,
                max_output_tokens: None,
                temperature: None,
                top_p: None,
                top_k: None,
                reasoning_effort: None,
                capabilities: None,
            };
            apply_local_parameters_to_model_entry(&mut entry, saved_params);
            cfg.llm.connections.push(ConnectionConfig {
                id: conn_id.clone(),
                endpoint: v1_ep,
                protocol: Some("chat_completions".into()),
                provider: Some("local".into()),
                api_key: None,
                api_key_env: None,
                models: vec![entry],
            });
        }
        cfg.llm.default_model = Some(DefaultModelSelection {
            connection: conn_id,
            model: model_name,
        });
    } else if let Some(ref mid) = override_model {
        if let Some((conn_id, model_name)) = resolve_requested_model_selection(store, cfg, mid) {
            if let Some(local_id) = conn_id.strip_prefix("local:") {
                if !cfg.llm.connections.iter().any(|c| c.id == conn_id) {
                    let running = LocalModelProcessManager::global().list_running_models();
                    if let Some(rt) = running
                        .iter()
                        .find(|r| r.str_any(&["id"]) == Some(local_id))
                    {
                        if let Some(ep) = rt.str_any(&["endpoint"]) {
                            let (local_ctx, local_compact) =
                                read_local_model_limits(store, local_id, Some(rt));
                            let local_rec = store
                                .get_module_record::<Value>("local_model", local_id)
                                .ok()
                                .flatten();
                            let mut entry = ModelEntry {
                                id: model_name.clone(),
                                context_window: local_ctx,
                                compact_threshold_tokens: local_compact,
                                max_output_tokens: None,
                                temperature: None,
                                top_p: None,
                                top_k: None,
                                reasoning_effort: None,
                                capabilities: None,
                            };
                            apply_local_parameters_to_model_entry(
                                &mut entry,
                                local_rec.as_ref().and_then(|r| r.get("parameters")),
                            );
                            cfg.llm.connections.push(ConnectionConfig {
                                id: conn_id.clone(),
                                endpoint: format!("{}/v1", ep.trim_end_matches('/')),
                                protocol: Some("chat_completions".into()),
                                provider: Some("local".into()),
                                api_key: None,
                                api_key_env: None,
                                models: vec![entry],
                            });
                        }
                    }
                }
            }
            cfg.llm.default_model = Some(DefaultModelSelection {
                connection: conn_id,
                model: model_name,
            });
        } else if let Some(ref src) = override_source {
            if cfg
                .llm
                .connections
                .iter()
                .any(|c| c.id == *src && c.models.iter().any(|m| m.id == *mid))
            {
                cfg.llm.default_model = Some(DefaultModelSelection {
                    connection: src.clone(),
                    model: mid.clone(),
                });
            }
        } else {
            let running = LocalModelProcessManager::global().list_running_models();
            if let Some(rt) = running
                .iter()
                .find(|r| r.str_any(&["id"]) == Some(mid.as_str()))
            {
                if let Some(ep) = rt.str_any(&["endpoint"]) {
                    let (local_ctx, local_compact) = read_local_model_limits(store, mid, Some(rt));
                    let conn_id = format!("local:{mid}");
                    let v1_ep = format!("{}/v1", ep.trim_end_matches('/'));
                    let served_name = rt
                        .str_any(&["model"])
                        .filter(|s| !s.is_empty())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| mid.clone());
                    if !cfg.llm.connections.iter().any(|c| c.id == conn_id) {
                        cfg.llm.connections.push(ConnectionConfig {
                            id: conn_id.clone(),
                            endpoint: v1_ep,
                            protocol: Some("chat_completions".into()),
                            provider: Some("local".into()),
                            api_key: None,
                            api_key_env: None,
                            models: vec![ModelEntry {
                                id: served_name.clone(),
                                context_window: local_ctx,
                                compact_threshold_tokens: local_compact,
                                max_output_tokens: None,
                                temperature: None,
                                top_p: None,
                                top_k: None,
                                reasoning_effort: None,
                                capabilities: None,
                            }],
                        });
                    }
                    cfg.llm.default_model = Some(DefaultModelSelection {
                        connection: conn_id,
                        model: served_name,
                    });
                }
            }
        }
    }
    Ok(())
}
