// SPDX-License-Identifier: Apache-2.0
//! Conversation control-plane helpers, context assembly, MCP settings, git worktrees, and auxiliary dispatch.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use nola_engine::{
    approve_agent_plan, is_plan_mode, load_session_plan, load_session_todos, set_plan_mode,
    EffectivePolicy, ModelCaller,
};
use nola_modules::a2ui::list_conversation_surfaces;
use nola_modules::{
    built_in_role_templates, ExtendedGoalRecord, GoalWorker, LocalModelProcessManager,
    ModulesSuite, RoomRuntime,
};
use nola_store::{EventPage, Store};
use nola_tools::git::GitTool;
use nola_tools::{ToolContext, ToolHandler};
use nola_types::{
    new_id, now_ms, sha256_hex, AgentRoom, CapabilityDomain, ExpertPeer, FrozenSystemBlock,
    GoalStatus, McpServerConfig, McpTransport, MemoryItem, PermissionProfile, ToolSchema, ToolSpec,
    ToolTier,
};
use serde_json::{json, Value};

use crate::config::{
    load_active_config, resolve_model_route, ConnectionConfig, DefaultModelSelection, ModelEntry,
};
use crate::web_api::{
    ensure_source_store_epoch, load_conversation_knowledge, memory_item_to_record_with_store,
    ms_to_rfc3339,
};

use super::activity::build_goal_projection;
use super::paired::collect_conversation_resources;

pub(super) fn is_allowed_module_kind(kind: &str) -> bool {
    matches!(
        kind,
        "goal" | "sop" | "automation" | "data_source" | "agent_room" | "plugin" | "local_model"
    )
}

pub(super) fn run_automation_bash_script(script: &str, cwd: &Path) -> Result<String, String> {
    run_automation_bash_script_with_timeout(script, cwd, Duration::from_secs(60))
}

pub(super) fn run_automation_bash_script_with_timeout(
    script: &str,
    cwd: &Path,
    timeout: Duration,
) -> Result<String, String> {
    let mut cmd = Command::new("bash");
    cmd.args(["-lc", script])
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn bash script: {e}"))?;
    #[cfg(unix)]
    let pgid = child.id() as libc::pid_t;
    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();
    let (out_tx, out_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
    let (err_tx, err_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = stdout_pipe {
            let _ = p.take(256 * 1024).read_to_end(&mut buf);
        }
        let _ = out_tx.send(buf);
    });
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = stderr_pipe {
            let _ = p.take(64 * 1024).read_to_end(&mut buf);
        }
        let _ = err_tx.send(buf);
    });
    let kill_process_group = |child: &mut std::process::Child| {
        #[cfg(unix)]
        if pgid > 0 {
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
        let _ = child.kill();
        let _ = child.wait();
    };
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) => {
                if Instant::now() >= deadline {
                    kill_process_group(&mut child);
                    let _ = out_rx.recv_timeout(Duration::from_millis(200));
                    let _ = err_rx.recv_timeout(Duration::from_millis(200));
                    return Err(format!(
                        "script automation timed out after {}s",
                        timeout.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                kill_process_group(&mut child);
                return Err(format!("script wait failed: {e}"));
            }
        }
    };
    let stdout = String::from_utf8_lossy(
        &out_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or_default(),
    )
    .into_owned();
    let stderr = String::from_utf8_lossy(
        &err_rx
            .recv_timeout(Duration::from_secs(2))
            .unwrap_or_default(),
    )
    .into_owned();
    if !status.success() {
        let detail = if stderr.trim().is_empty() {
            format!("script exited with status {status}")
        } else {
            stderr.trim().to_string()
        };
        return Err(detail);
    }
    if stderr.trim().is_empty() {
        Ok(stdout)
    } else if stdout.trim().is_empty() {
        Ok(stderr)
    } else {
        Ok(format!("{stdout}\n[stderr]\n{stderr}"))
    }
}

pub(super) fn filter_superseded_memories(
    store: &Store,
    items: Vec<MemoryItem>,
) -> (Vec<Value>, Vec<MemoryItem>) {
    let projected: Vec<(Value, MemoryItem)> = items
        .into_iter()
        .map(|item| {
            let rec = memory_item_to_record_with_store(store, &item);
            (rec, item)
        })
        .collect();
    let mut superseded_ids: HashSet<String> = HashSet::new();
    for (rec, _) in &projected {
        if let Some(arr) = rec.get("supersedes").and_then(|v| v.as_array()) {
            for id in arr.iter().filter_map(|v| v.as_str()) {
                if !id.trim().is_empty() {
                    superseded_ids.insert(id.to_string());
                }
            }
        }
    }
    let mut active_records = Vec::new();
    let mut active_items = Vec::new();
    for (rec, item) in projected {
        if !superseded_ids.contains(&item.id) {
            active_records.push(rec);
            active_items.push(item);
        }
    }
    (active_records, active_items)
}

pub(super) fn extract_hybrid_device_tool_specs(body: &Value) -> Vec<(ToolSpec, String)> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let sources = [
        body.get("deviceTools").and_then(|v| v.as_array()),
        body.get("device_tools").and_then(|v| v.as_array()),
        body.pointer("/device_bridge/tools")
            .and_then(|v| v.as_array()),
        body.pointer("/deviceBridge/tools")
            .and_then(|v| v.as_array()),
    ];
    for arr in sources.into_iter().flatten() {
        for dt in arr {
            let fn_obj = dt.pointer("/schema/function");
            let Some(name) = dt
                .get("name")
                .or_else(|| dt.get("tool_id"))
                .or_else(|| fn_obj.and_then(|f| f.get("name")))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if !seen.insert(name.to_string()) {
                continue;
            }
            let desc = dt
                .get("description")
                .or_else(|| fn_obj.and_then(|f| f.get("description")))
                .and_then(|v| v.as_str())
                .unwrap_or("Client-executed hybrid device tool")
                .to_string();
            let params = dt
                .get("parameters")
                .or_else(|| fn_obj.and_then(|f| f.get("parameters")))
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
            let capability = dt
                .get("capability")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("none")
                .to_string();
            let spec = ToolSpec {
                schema: ToolSchema {
                    name: name.to_string(),
                    description: desc,
                    parameters: params,
                },
                tier: ToolTier::Core,
                domain: CapabilityDomain::InteractiveUi,
                read_only: dt
                    .get("read_only")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false),
            };
            out.push((spec, capability));
        }
    }
    out
}

pub(super) use crate::config::resolve_requested_model_selection;

pub(super) fn mcp_baseline_matches(
    baseline: &Value,
    saved: &Value,
    current: &[(McpServerConfig, i64)],
) -> bool {
    let mut revisions = BTreeMap::new();
    for row in saved.as_array().into_iter().flatten() {
        if let Some(id) = row["server_id"].as_str().or(row["id"].as_str()) {
            revisions.insert(id, row["revision"].as_i64());
        }
    }
    for (cfg, revision) in current {
        revisions.insert(cfg.id.as_str(), Some(*revision));
    }
    baseline.as_array().is_some_and(|rows| {
        rows.len() == revisions.len()
            && rows.iter().all(|row| {
                row["server_id"]
                    .as_str()
                    .is_some_and(|id| revisions.remove(id) == Some(row["revision"].as_i64()))
            })
    })
}

pub(super) fn replace_settings_mcp_servers(
    tx: &nola_store::StoreTx<'_>,
    entries: &[Value],
    saved: &Value,
    current: &[(McpServerConfig, i64)],
) -> Result<(Vec<Value>, Vec<String>, Vec<String>), nola_store::StoreError> {
    use crate::web_api::project_store_mcp_server;
    let mut rows = Vec::new();
    let mut changed = Vec::new();
    let mut removed = Vec::new();
    let mut kept = HashSet::new();
    for entry in entries {
        let mut cfg = parse_mcp_server_config(entry, None);
        let existing = current.iter().find(|(old, _)| old.id == cfg.id);
        if let Some((old, _)) = existing {
            if entry.get("transport").is_none() {
                cfg.transport = old.transport;
            }
            if entry.get("env").is_none() {
                cfg.env.clone_from(&old.env);
            }
            if entry.get("headers").is_none() {
                cfg.headers.clone_from(&old.headers);
            }
            if entry.get("oauth_client_id").is_none() {
                cfg.oauth_client_id.clone_from(&old.oauth_client_id);
            }
            if entry.get("oauth_scopes").is_none() {
                cfg.oauth_scopes.clone_from(&old.oauth_scopes);
            }
        }
        let prior = saved
            .as_array()
            .into_iter()
            .flatten()
            .find(|row| row["server_id"].as_str().or(row["id"].as_str()) == Some(&cfg.id));
        let revision = existing.map(|(_, revision)| *revision).unwrap_or(1);
        let display = project_store_mcp_server(&cfg, revision, Some(entry));
        let config_changed = existing.is_none_or(|(old, _)| old != &cfg);
        if config_changed || display != project_store_mcp_server(&cfg, revision, prior) {
            tx.upsert_mcp_server(&cfg)?;
        }
        if config_changed {
            changed.push(cfg.id.clone());
        }
        kept.insert(cfg.id);
        rows.push(display);
    }
    for (old, _) in current {
        if !kept.contains(&old.id) {
            tx.delete_mcp_server(&old.id)?;
            removed.push(old.id.clone());
        }
    }
    Ok((rows, changed, removed))
}

pub(super) fn parse_mcp_server_config(body: &Value, path_id: Option<&str>) -> McpServerConfig {
    let id = path_id
        .map(ToString::to_string)
        .or_else(|| {
            body.get("id")
                .or_else(|| body.get("server_id"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
        })
        .unwrap_or_else(new_id);
    let name = body
        .get("name")
        .or_else(|| body.get("display_name"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&id)
        .to_string();
    let url = body
        .get("url")
        .or_else(|| body.get("endpoint"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string);
    // Support BOTH string-form `"command": "npx"` AND array-form `"command": ["npx", "-y", "pkg"]`!
    let mut cmd_args_from_array: Vec<String> = Vec::new();
    let command = match body.get("command") {
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
        Some(Value::Array(arr)) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect();
            let mut it = parts.into_iter();
            let first = it.next().filter(|s| !s.trim().is_empty());
            cmd_args_from_array = it.collect();
            first
        }
        _ => None,
    };
    let transport_raw =
        body.get("transport")
            .and_then(|v| v.as_str())
            .unwrap_or(if url.is_some() {
                "streamable_http"
            } else {
                "stdio"
            });
    let transport = match transport_raw.trim().to_ascii_lowercase().as_str() {
        "sse" | "server_sent_events" => McpTransport::ServerSentEvents,
        "http" | "streamable_http" => McpTransport::StreamableHttp,
        _ => McpTransport::Stdio,
    };
    let mut args: Vec<String> = cmd_args_from_array;
    if let Some(a) = body.get("args").and_then(|v| v.as_array()) {
        for x in a {
            if let Some(s) = x.as_str() {
                args.push(s.to_string());
            }
        }
    }
    let env: BTreeMap<String, String> = body
        .get("env")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let headers: BTreeMap<String, String> = body
        .get("headers")
        .and_then(|v| v.as_object())
        .map(|m| {
            m.iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let enabled = body
        .get("enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let oauth_client_id = body
        .get("oauth_client_id")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string);
    let oauth_scopes: Vec<String> = body
        .get("oauth_scopes")
        .and_then(|v| v.as_array())
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();

    McpServerConfig {
        id,
        name,
        transport,
        enabled,
        command,
        args,
        env,
        url,
        headers,
        oauth_client_id,
        oauth_scopes,
    }
}

pub(super) fn conversation_source_projection(
    store: &Store, suite: &ModulesSuite, conversation: &str,
) -> Result<Value, (&'static str, String)> {
    let session = store.get_session(conversation).map_err(|e| ("storage_error", e.to_string()))?;
    let mut cfg = load_active_config(store);
    apply_conversation_model_selection(store, &mut cfg, session.as_ref(), &Value::Null);
    let cloud = resolve_model_route(&cfg).ok().is_none_or(|route| {
        !LocalModelProcessManager::verifies_local_route(&route)
            || !crate::config::resolve_fallback_routes(&cfg).iter().all(LocalModelProcessManager::verifies_local_route)
    });
    let selections = crate::daemon::dispatch_command(store, suite, "data_source", &json!({
        "command": {"type":"resolve_for_conversation","conversation_id":conversation,"discloses_to_cloud":cloud}
    }))?;
    let records: BTreeMap<_, _> = suite.list_records::<Value>("data_source")
        .map_err(|e| ("storage_error", e.to_string()))?
        .into_iter()
        .filter_map(|record| Some((record["id"].as_str()?.to_owned(), record)))
        .collect();
    let selections = selections.as_array().ok_or(("internal_error", "Missing source selection projection".into()))?;
    let items: Vec<_> = selections.iter().filter_map(|selection| {
        let id = selection["source_id"].as_str()?;
        let record = crate::web_api::normalize_data_source_record(records.get(id)?);
        Some(json!({"id":id,"name":record["name"],"kind":record["kind"],
            "location":record["location"],"enabled":selection["enabled"],"blocked":selection["can_select"] != true}))
    }).collect();
    // Historical Web clients read these lists when preparing a full replacement.
    // Project them from the same decisions as the inspector so a newer client's
    // selection survives an edit to a different source by an older client.
    let selected = |enabled| items.iter().filter(|item| item["enabled"] == Value::Bool(enabled))
        .map(|item| &item["id"]).collect::<Vec<_>>();
    let enabled_ids = selected(true);
    let bindings = json!({"enabledIds":enabled_ids,"disabledIds":selected(false),"sources":enabled_ids});
    Ok(json!({"sources":bindings,"items":items}))
}

fn read_local_model_limits(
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

pub(super) fn apply_conversation_model_selection(
    store: &Store,
    cfg: &mut crate::config::AppliedConfig,
    sess: Option<&nola_types::Session>,
    body: &Value,
) {
    // Respect per-conversation or per-request model override (including `model_intent`,
    // running `selectedModelSource == "local"`, AND user-created remote model UUIDs in KV `web_model_profiles`!)
    let model_intent_val = body.get("model_intent").or_else(|| body.get("modelIntent"));
    let intent_source = model_intent_val.and_then(|mi| {
        mi.get("source")
            .or_else(|| mi.get("connection_id"))
            .or_else(|| mi.get("model_source"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    });
    let intent_model = model_intent_val.and_then(|mi| {
        mi.as_str()
            .or_else(|| {
                mi.get("profile_id")
                    .or_else(|| mi.get("model_id"))
                    .or_else(|| mi.get("modelId"))
                    .and_then(|v| v.as_str())
            })
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "automatic" && *s != "inherit")
            .map(ToString::to_string)
    });
    let explicit_source_field = body
        .get("selectedModelSource")
        .or_else(|| body.get("modelSource"))
        .or_else(|| body.get("model_source"))
        .and_then(|v| v.as_str());
    let override_source = match explicit_source_field {
        // Explicit `""` clears any previous session `local` binding when switching back to cloud.
        Some(raw) if raw.trim().is_empty() => None,
        Some(raw) => Some(raw.trim().to_string()),
        None => intent_source.or_else(|| sess.and_then(|s| s.model_connection.clone())),
    };
    let override_model = body
        .get("modelId")
        .or_else(|| body.get("selectedModelId"))
        .or_else(|| body.get("model_id"))
        .and_then(|v| v.as_str())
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
        let active_local = wanted_id
            .and_then(|wid| {
                running
                    .iter()
                    .find(|r| r.get("id").and_then(|v| v.as_str()) == Some(wid))
            })
            .or_else(|| running.first());
        if let Some(rt) = active_local {
            if let Some(ep) = rt.get("endpoint").and_then(|v| v.as_str()) {
                let local_id = rt
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("local-model")
                    .to_string();
                let (local_ctx, local_compact) = read_local_model_limits(store, &local_id, Some(rt));
                let conn_id = format!("local:{local_id}");
                let model_name = override_model.clone().unwrap_or_else(|| local_id.clone());
                let v1_ep = format!("{}/v1", ep.trim_end_matches('/'));
                if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
                    existing.endpoint = v1_ep;
                    if let Some(m) = existing.models.iter_mut().find(|m| m.id == model_name) {
                        if m.context_window.is_none() {
                            m.context_window = local_ctx;
                        }
                        if m.compact_threshold_tokens.is_none() {
                            m.compact_threshold_tokens = local_compact;
                        }
                    } else {
                        existing.models.push(ModelEntry {
                            id: model_name.clone(),
                            context_window: local_ctx,
                            compact_threshold_tokens: local_compact,
                            max_output_tokens: None,
                            temperature: None,
                            top_p: None,
                            top_k: None,
                            reasoning_effort: None,
                            capabilities: None,
                        });
                    }
                } else {
                    cfg.llm.connections.push(ConnectionConfig {
                        id: conn_id.clone(),
                        endpoint: v1_ep,
                        protocol: Some("chat_completions".into()),
                        provider: Some("local".into()),
                        api_key: None,
                        api_key_env: None,
                        models: vec![ModelEntry {
                            id: model_name.clone(),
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
                    model: model_name,
                });
            }
        }
    } else if let Some(ref mid) = override_model {
        if let Some((conn_id, model_name)) = resolve_requested_model_selection(store, cfg, mid) {
            if let Some(local_id) = conn_id.strip_prefix("local:") {
                if !cfg.llm.connections.iter().any(|c| c.id == conn_id) {
                    let running = LocalModelProcessManager::global().list_running_models();
                    if let Some(rt) = running
                        .iter()
                        .find(|r| r.get("id").and_then(|v| v.as_str()) == Some(local_id))
                    {
                        if let Some(ep) = rt.get("endpoint").and_then(|v| v.as_str()) {
                            let (local_ctx, local_compact) =
                                read_local_model_limits(store, local_id, Some(rt));
                            cfg.llm.connections.push(ConnectionConfig {
                                id: conn_id.clone(),
                                endpoint: format!("{}/v1", ep.trim_end_matches('/')),
                                protocol: Some("chat_completions".into()),
                                provider: Some("local".into()),
                                api_key: None,
                                api_key_env: None,
                                models: vec![ModelEntry {
                                    id: model_name.clone(),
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
                    }
                }
            }
            cfg.llm.default_model = Some(DefaultModelSelection {
                connection: conn_id,
                model: model_name,
            });
        } else if let Some(ref src) = override_source {
            if cfg.llm.connections.iter().any(|c| c.id == *src) {
                cfg.llm.default_model = Some(DefaultModelSelection {
                    connection: src.clone(),
                    model: mid.clone(),
                });
            }
        } else {
            // Fall back to matching a running local model by ID
            let running = LocalModelProcessManager::global().list_running_models();
            if let Some(rt) = running
                .iter()
                .find(|r| r.get("id").and_then(|v| v.as_str()) == Some(mid.as_str()))
            {
                if let Some(ep) = rt.get("endpoint").and_then(|v| v.as_str()) {
                    let (local_ctx, local_compact) = read_local_model_limits(store, mid, Some(rt));
                    let conn_id = format!("local:{mid}");
                    let v1_ep = format!("{}/v1", ep.trim_end_matches('/'));
                    if !cfg.llm.connections.iter().any(|c| c.id == conn_id) {
                        cfg.llm.connections.push(ConnectionConfig {
                            id: conn_id.clone(),
                            endpoint: v1_ep,
                            protocol: Some("chat_completions".into()),
                            provider: Some("local".into()),
                            api_key: None,
                            api_key_env: None,
                            models: vec![ModelEntry {
                                id: mid.clone(),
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
                        model: mid.clone(),
                    });
                }
            }
        }
    }

}

pub(super) fn collect_conversation_context_blocks(
    store: &Store,
    suite: &ModulesSuite,
    conversation_id: &str,
    settings: &Value,
    discloses_to_cloud: bool,
) -> Vec<FrozenSystemBlock> {
    let mut extra = Vec::new();

    // 1. Agent Settings custom_system_prompt + local dev tools policy note
    if let Some(custom_prompt) = settings
        .get("custom_system_prompt")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        extra.push(FrozenSystemBlock {
            id: "agent_custom_system_prompt".into(),
            text: custom_prompt.to_string(),
        });
    }
    if settings
        .get("enable_local_dev_tools")
        .and_then(|v| v.as_bool())
        == Some(false)
    {
        extra.push(FrozenSystemBlock {
            id: "agent_local_dev_tools_disabled".into(),
            text: "Local development tools (shell, filesystem edits, git, code execution) are disabled by host settings.".into(),
        });
    }

    // 2. Per-conversation goal (`conv_goal:{id}`)
    if let Ok(goal) = current_conversation_goal(store, conversation_id) {
        if let Some(obj) = goal.as_object() {
            let title = obj
                .get("title")
                .or_else(|| obj.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let desc = obj
                .get("description")
                .or_else(|| obj.get("objective"))
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let status = obj
                .get("status")
                .and_then(|v| v.as_str())
                .unwrap_or("active");
            if !title.is_empty() || !desc.is_empty() {
                extra.push(FrozenSystemBlock {
                    id: "conversation_goal".into(),
                    text: format!("[Conversation Goal ({status})]\nTitle: {title}\n{desc}"),
                });
            }
        }
    }

    // 3. Per-conversation knowledge (`conv_knowledge:{id}`)
    let knowledge = load_conversation_knowledge(store, conversation_id);
    let summary = knowledge
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let key_points = knowledge
        .get("keyPointsMarkdown")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let wiki = knowledge
        .get("wikiMarkdown")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim();
    let mut k_parts = Vec::new();
    if !summary.is_empty() {
        k_parts.push(format!("Summary:\n{summary}"));
    }
    if !key_points.is_empty() && key_points != summary {
        k_parts.push(format!("Key Points:\n{key_points}"));
    }
    if !wiki.is_empty() {
        k_parts.push(format!("Knowledge Notes:\n{wiki}"));
    }
    if !k_parts.is_empty() {
        extra.push(FrozenSystemBlock {
            id: "conversation_knowledge".into(),
            text: format!("[Conversation Knowledge]\n{}", k_parts.join("\n\n")),
        });
    }

    extra.extend(nola_modules::source_access::conversation_source_blocks(
        store, conversation_id, discloses_to_cloud,
    ));

    // 5. Active subagent-callable Experts (`expert_peer` records)
    let all_experts: Vec<Value> = suite.list_records("expert_peer").unwrap_or_default();
    let mut expert_lines = Vec::new();
    for exp in &all_experts {
        let avail = exp
            .get("availability")
            .and_then(|v| v.as_str())
            .unwrap_or("active");
        if avail.eq_ignore_ascii_case("disabled") || avail.eq_ignore_ascii_case("archived") {
            continue;
        }
        let callable = exp
            .pointer("/defaults/subagentCallable")
            .or_else(|| exp.get("subagent_callable"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        if !callable {
            continue;
        }
        let eid = exp.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
        let name = exp
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if eid.is_empty() || name.is_empty() {
            continue;
        }
        let desc = exp
            .get("description")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("");
        let tools: Vec<&str> = exp
            .get("allowed_tools")
            .and_then(|v| v.as_array())
            .filter(|a| !a.is_empty())
            .or_else(|| {
                exp.pointer("/defaults/allowedTools")
                    .and_then(|v| v.as_array())
            })
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let tool_note = if tools.is_empty() {
            "tools: all default".to_string()
        } else {
            format!("tools: {}", tools.join(", "))
        };
        if desc.is_empty() {
            expert_lines.push(format!("- @{name} (id={eid}; {tool_note})"));
        } else {
            expert_lines.push(format!("- @{name} (id={eid}; {tool_note}) — {desc}"));
        }
    }
    if !expert_lines.is_empty() {
        extra.push(FrozenSystemBlock {
            id: "available_subagent_experts".into(),
            text: format!(
                "[Available Experts (Callable as Subagents)]\nYou can directly invoke any of these saved experts as a focused subagent via `delegate_expert` or `spawn_agent(expert=...)` when delegating specialized work helps the user's request:\n{}",
                expert_lines.join("\n")
            ),
        });
    }

    extra
}

pub(super) fn execute_documents_search(
    store: &Store,
    workspace_root: &Path,
    raw_query: &str,
    source_ids: Option<&[String]>,
    limit: usize,
) -> Value {
    let q = raw_query.trim();
    let doc_hits: Vec<Value> = store
        .search_doc_chunks(source_ids, q, limit)
        .unwrap_or_default()
        .into_iter()
        .map(|h| {
            let snippet: String = h.content.chars().take(400).collect();
            json!({
                "kind": "document_chunk",
                "id": h.id,
                "sourceId": h.source_id,
                "source_id": h.source_id,
                "path": h.path,
                "chunkIndex": h.chunk_index,
                "content": h.content,
                "snippet": snippet,
                "sha256": h.sha256,
                "score": h.score,
                "updatedAtMs": h.updated_at_ms
            })
        })
        .collect();
    let mem_hits: Vec<Value> = store
        .search_memory(q, None, limit.min(20))
        .unwrap_or_default()
        .into_iter()
        .map(|m| {
            json!({
                "kind": "memory",
                "id": m.id,
                "title": m.title,
                "snippet": m.content
            })
        })
        .collect();
    let mut file_hits: Vec<Value> = Vec::new();
    if !q.is_empty() {
        let q_lower = q.to_ascii_lowercase();
        if let Ok(entries) = fs::read_dir(workspace_root) {
            for entry in entries.flatten().take(100) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.to_ascii_lowercase().contains(&q_lower) {
                    file_hits.push(json!({"kind": "file", "path": name}));
                }
            }
        }
    }
    json!({
        "ok": true,
        "query": q,
        "count": doc_hits.len(),
        "documents": doc_hits,
        "chunks": doc_hits,
        "hits": doc_hits,
        "memory": mem_hits,
        "files": file_hits
    })
}

pub(super) fn parse_git_worktree_porcelain(raw: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_head: Option<String> = None;
    let mut cur_branch: Option<String> = None;
    let mut cur_bare = false;
    let mut cur_detached = false;
    let flush = |out: &mut Vec<Value>,
                 path: &mut Option<String>,
                 head: &mut Option<String>,
                 branch: &mut Option<String>,
                 bare: &mut bool,
                 detached: &mut bool| {
        if let Some(p) = path.take() {
            let is_main = out.is_empty();
            out.push(json!({
                "path": p,
                "head": head.take().unwrap_or_default(),
                "branch": branch.take(),
                "bare": *bare,
                "detached": *detached,
                "isMain": is_main,
                "is_main": is_main
            }));
            *bare = false;
            *detached = false;
        }
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            flush(
                &mut out,
                &mut cur_path,
                &mut cur_head,
                &mut cur_branch,
                &mut cur_bare,
                &mut cur_detached,
            );
        } else if let Some(p) = trimmed.strip_prefix("worktree ") {
            flush(
                &mut out,
                &mut cur_path,
                &mut cur_head,
                &mut cur_branch,
                &mut cur_bare,
                &mut cur_detached,
            );
            cur_path = Some(p.trim().to_string());
        } else if let Some(h) = trimmed.strip_prefix("HEAD ") {
            cur_head = Some(h.trim().to_string());
        } else if let Some(b) = trimmed.strip_prefix("branch ") {
            cur_branch = Some(
                b.trim()
                    .strip_prefix("refs/heads/")
                    .unwrap_or(b.trim())
                    .to_string(),
            );
        } else if trimmed == "bare" {
            cur_bare = true;
        } else if trimmed == "detached" {
            cur_detached = true;
        }
    }
    flush(
        &mut out,
        &mut cur_path,
        &mut cur_head,
        &mut cur_branch,
        &mut cur_bare,
        &mut cur_detached,
    );
    out
}

pub(super) fn save_automation_revision(store: &Store, id: &str, revision: i64, updated: &Value) -> (u16, Value) {
    let result = store.with_write_tx(|tx| {
        let Some(current) = tx.get_module_record::<Value>("automation", id)? else {
            return Ok(false);
        };
        if current["revision"].as_i64().unwrap_or(1) != revision {
            return Ok(false);
        }
        tx.put_module_record("automation", id, updated)?;
        Ok(true)
    });
    match result {
        Ok(true) => (200, json!({"success": true, "ok": true, "action": updated})),
        Ok(false) => (409, json!({"code": "automation_revision_conflict", "error": "revision_conflict"})),
        Err(err) => (500, json!({"error": err.to_string()})),
    }
}

pub(super) fn handle_workspace_worktrees(
    workspace_root: &Path,
    is_post: bool,
    body: &Value,
) -> (u16, Value) {
    let raw_action = if !is_post {
        "worktree_list"
    } else {
        body.get("action")
            .or_else(|| body.get("operation"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("worktree_list")
    };
    let git_action = match raw_action {
        "list" | "worktree_list" => "worktree_list",
        "create" | "add" | "worktree_create" => "worktree_create",
        "remove" | "delete" | "worktree_remove" => "worktree_remove",
        "integrate" | "merge" | "worktree_integrate" => "worktree_integrate",
        other => {
            return (
                400,
                json!({"ok": false, "error": "unsupported_worktree_action", "action": other}),
            );
        }
    };
    let mut args = json!({ "action": git_action });
    let explicit_target = body
        .get("target")
        .or_else(|| body.get("path"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let branch_opt = body
        .get("branch")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let mut generated_target: Option<String> = None;
    if let Some(target) = explicit_target {
        args["target"] = json!(target);
    } else if git_action == "worktree_create" {
        if let Some(branch) = branch_opt {
            let safe_branch: String = branch
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                        c
                    } else {
                        '-'
                    }
                })
                .collect();
            let safe_branch = safe_branch.trim_matches(|c| c == '.' || c == '-');
            let folder = if safe_branch.is_empty() {
                format!("wt-{}", &new_id()[..8])
            } else {
                safe_branch.to_string()
            };
            let wt_parent = workspace_root.join(".nola/worktrees");
            let _ = fs::create_dir_all(&wt_parent);
            let rel_target = format!(".nola/worktrees/{folder}");
            args["target"] = json!(rel_target);
            generated_target = Some(rel_target);
        }
    }
    if let Some(branch) = branch_opt {
        args["branch"] = json!(branch);
    }
    if let Some(strategy) = body.get("strategy").and_then(|v| v.as_str()) {
        args["strategy"] = json!(strategy);
    }
    if git_action == "worktree_remove" {
        if let Some(force) = body.get("force").and_then(|v| v.as_bool()) {
            args["force"] = json!(force);
        }
    }

    let ctx = ToolContext::new(workspace_root);
    let res = GitTool.execute(&ctx, args);
    let model_val = res.payload.to_model_value();
    let summary_text = res.payload.ui_summary().to_string();
    if res.is_error {
        if git_action == "worktree_list"
            && model_val["error"] == "git_failed"
            && workspace_root.is_dir()
            && !crate::web_api::workspace_is_git_repository(workspace_root)
        {
            return (200, json!({"ok": true, "action": git_action, "isRepository": false, "worktrees": []}));
        }
        return (
            400,
            json!({
                "ok": false,
                "action": git_action,
                "error": summary_text,
                "detail": model_val
            }),
        );
    }
    if git_action == "worktree_list" {
        let stdout = model_val
            .get("output")
            .or_else(|| model_val.get("stdout"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let worktrees = parse_git_worktree_porcelain(stdout);
        return (
            200,
            json!({
                "ok": true,
                "action": git_action,
                "worktrees": worktrees,
                "isRepository": true,
                "output": stdout,
                "summary": summary_text
            }),
        );
    }
    // After create/remove/integrate, also return updated worktree list for UI convenience.
    let list_res = GitTool.execute(&ctx, json!({"action": "worktree_list"}));
    let worktrees = if !list_res.is_error {
        let mv = list_res.payload.to_model_value();
        let stdout = mv
            .get("output")
            .or_else(|| mv.get("stdout"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        parse_git_worktree_porcelain(&stdout)
    } else {
        Vec::new()
    };
    let created_wt = if git_action == "worktree_create" {
        worktrees
            .iter()
            .find(|w| {
                branch_opt.is_some_and(|b| w.get("branch").and_then(|v| v.as_str()) == Some(b))
                    || generated_target.as_deref().is_some_and(|t| {
                        w.get("path")
                            .and_then(|v| v.as_str())
                            .is_some_and(|p| p.ends_with(t))
                    })
            })
            .cloned()
    } else {
        None
    };
    (
        200,
        json!({
            "ok": true,
            "action": git_action,
            "result": model_val,
            "worktree": created_wt,
            "worktrees": worktrees,
            "summary": summary_text
        }),
    )
}

fn historical_goal_is_bound(
    store: &Store,
    conv_id: &str,
    goal_id: &str,
    binding: &Value,
) -> Result<bool, nola_store::StoreError> {
    let owner = binding["conversation_id"]
        .as_str()
        .or(binding["conversationId"].as_str());
    if owner != Some(conv_id) {
        return Ok(false);
    }
    if binding["owns_record"] == true {
        return Ok(true);
    }
    let key = format!("conv_goal:{conv_id}");
    Ok(!store
        .list_kv_prefix("conv_goal:")?
        .iter()
        .any(|(other, value)| other != &key && value["id"].as_str() == Some(goal_id)))
}

pub(super) fn current_conversation_goal(
    store: &Store,
    conv_id: &str,
) -> Result<Value, nola_store::StoreError> {
    let mut binding = store
        .get_kv(&format!("conv_goal:{conv_id}"))?
        .unwrap_or(Value::Null);
    let Some(id) = binding["id"].as_str() else {
        return Ok(binding);
    };
    if !historical_goal_is_bound(store, conv_id, id, &binding)? {
        return Ok(Value::Null);
    }
    let Some(record) = store.get_module_record::<ExtendedGoalRecord>("goal", id)? else {
        return Ok(Value::Null);
    };
    let state = match record.status {
        GoalStatus::Failed if binding["cancelled"] == true => "cancelled",
        GoalStatus::Pending if record.next_retry_at_ms.is_some() => "scheduled",
        GoalStatus::Pending => "pending",
        GoalStatus::Running => "running",
        GoalStatus::Paused if record.is_needs_user() => "needs_user",
        GoalStatus::Paused => "paused",
        GoalStatus::Completed => "completed",
        GoalStatus::Failed => "failed",
    };
    if let Value::Object(row) = serde_json::to_value(&record)? {
        binding
            .as_object_mut()
            .expect("goal binding has an ID")
            .extend(row);
    }
    binding["description"] = json!(record.objective);
    binding["controlState"] = json!(state);
    binding["updatedAt"] = json!(ms_to_rfc3339(record.updated_at_ms));
    binding["next_wake_at_epoch_ms"] = json!(record.next_retry_at_ms);
    Ok(binding)
}

pub(super) fn clear_conversation_goal(store: &Store, conv_id: &str) -> Result<(), nola_store::StoreError> {
    store.with_write_tx(|tx| tx.clear_conversation_goal(conv_id))
}

pub(super) fn handle_conversation_goal_control(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    host_id: &str,
    conv_id: &str,
    body: &Value,
) -> (u16, Value) {
    let epoch = ensure_source_store_epoch(store);
    let key = format!("conv_goal:{conv_id}");
    let tombstone_key = format!("conversation_tombstone:{conv_id}");
    match store.get_kv(&tombstone_key) {
        Ok(Some(_)) => return (410, json!({"error":"conversation_deleted"})),
        Err(err) => return (500, json!({"error":err.to_string()})),
        Ok(None) => {}
    }
    let existing_kv = match store.get_kv(&key) {
        Ok(value) => value,
        Err(err) => return (500, json!({"error": err.to_string()})),
    };
    if let Some(expected) = body
        .get("expectedRevision")
        .or_else(|| body.get("expected_revision"))
    {
        if expected.as_u64().is_none()
            || expected.as_u64()
                != existing_kv
                    .as_ref()
                    .and_then(|row| row["revision"].as_u64())
        {
            return (409, json!({"error":"goal_revision_conflict"}));
        }
    }
    let control_obj = body.get("control").filter(|v| v.is_object());
    let raw_action = body
        .get("action")
        .or_else(|| body.get("operation"))
        .or_else(|| control_obj.and_then(|c| c.get("action").or_else(|| c.get("kind"))))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let existing_id = body
        .get("id")
        .or_else(|| body.get("goal_id"))
        .or_else(|| body.get("goalId"))
        .and_then(|v| v.as_str())
        .map(ToString::to_string)
        .or_else(|| {
            existing_kv.as_ref().and_then(|g| {
                g.get("id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
            })
        });

    let action = raw_action.unwrap_or_else(|| {
        if existing_id.is_some()
            && body.get("title").is_none()
            && body.get("objective").is_none()
            && body.get("description").is_none()
        {
            "run"
        } else if existing_kv
            .as_ref()
            .and_then(|v| v["id"].as_str())
            .is_some()
        {
            "update"
        } else {
            "create"
        }
    });

    let now = now_ms();
    let bound_id = existing_kv.as_ref().and_then(|value| value["id"].as_str());
    if bound_id.is_some() && existing_id.as_deref() != bound_id {
        return (409, json!({"error":"goal_ownership_mismatch"}));
    }
    let original = if let Some(id) = existing_id.as_deref() {
        match store.get_module_record::<ExtendedGoalRecord>("goal", id) {
            Ok(record) => record,
            Err(err) => return (500, json!({"error":err.to_string()})),
        }
    } else {
        None
    };
    if let (Some(bound), Some(binding)) = (bound_id, existing_kv.as_ref()) {
        match historical_goal_is_bound(store, conv_id, bound, binding) {
            Ok(true) if original.is_some() => {}
            Ok(_) => return (409, json!({"error":"goal_ownership_mismatch"})),
            Err(err) => return (500, json!({"error":err.to_string()})),
        }
    } else if original.is_some() {
        return (409, json!({"error":"goal_ownership_mismatch"}));
    } else if !matches!(action.to_ascii_lowercase().as_str(), "create" | "upsert" | "schedule" | "start") {
        return (404, json!({"error":"goal_not_found"}));
    }
    let mut record = original.clone().unwrap_or_else(|| {
        let gid = existing_id.clone().unwrap_or_else(new_id);
        let title = body
            .get("title")
            .or_else(|| control_obj.and_then(|c| c.get("title")))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                existing_kv
                    .as_ref()
                    .and_then(|g| g.get("title").and_then(|v| v.as_str()))
            })
            .unwrap_or("Conversation Goal")
            .to_string();
        let objective = body
            .get("objective")
            .or_else(|| body.get("description"))
            .or_else(|| control_obj.and_then(|c| c.get("objective").or_else(|| c.get("goal"))))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                existing_kv.as_ref().and_then(|g| {
                    g.get("objective")
                        .or_else(|| g.get("description"))
                        .and_then(|v| v.as_str())
                })
            })
            .unwrap_or(&title)
            .to_string();
        ExtendedGoalRecord {
            id: gid,
            title,
            objective,
            workspace_root: suite.workspace_root.display().to_string(),
            status: GoalStatus::Pending,
            progress_notes: Vec::new(),
            created_at_ms: now,
            updated_at_ms: now,
            lease_until_ms: None,
            retry_count: 0,
            next_retry_at_ms: None,
            needs_user_question: None,
            acceptance_criteria: Vec::new(),
            accepted: false,
        }
    });

    if let Some(t) = body
        .get("title")
        .or_else(|| control_obj.and_then(|c| c.get("title")))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        record.title = t.to_string();
    }
    if let Some(obj) = body
        .get("objective")
        .or_else(|| body.get("description"))
        .or_else(|| control_obj.and_then(|c| c.get("objective").or_else(|| c.get("goal"))))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        record.objective = obj.to_string();
    }
    if let Some(criteria) = body
        .get("acceptance_criteria")
        .or_else(|| body.get("acceptanceCriteria"))
        .and_then(|v| v.as_array())
    {
        record.acceptance_criteria = criteria
            .iter()
            .filter_map(|x| {
                x.as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
            })
            .collect();
    }

    let mut cancelled = false;
    let mut wake_at_epoch_ms = body
        .get("wakeAtEpochMs")
        .or_else(|| body.get("wake_at_epoch_ms"))
        .or_else(|| {
            control_obj.and_then(|c| c.get("wakeAtEpochMs").or_else(|| c.get("wake_at_epoch_ms")))
        })
        .and_then(|v| v.as_i64())
        .or_else(|| {
            existing_kv
                .as_ref()
                .and_then(|g| g.get("next_wake_at_epoch_ms").and_then(|v| v.as_i64()))
        });
    match action.to_ascii_lowercase().as_str() {
        "update" if record.status == GoalStatus::Paused => {}
        "create" | "upsert" | "update" => {
            record.status = GoalStatus::Pending;
            record.lease_until_ms = None;
            record.next_retry_at_ms = None;
        }
        "run" | "start" => {
            record.status = GoalStatus::Pending;
            record.lease_until_ms = None;
            record.next_retry_at_ms = None;
            record.needs_user_question = None;
        }
        "schedule" => {
            record.status = GoalStatus::Pending;
            record.lease_until_ms = None;
            record.next_retry_at_ms = wake_at_epoch_ms;
            if wake_at_epoch_ms.is_none() {
                wake_at_epoch_ms = Some(now.saturating_add(60_000));
                record.next_retry_at_ms = wake_at_epoch_ms;
            }
            record
                .progress_notes
                .push("Scheduled via goal control".into());
        }
        "pause" => {
            record.status = GoalStatus::Paused;
            record.lease_until_ms = None;
            record.progress_notes.push("Paused via goal control".into());
        }
        "resume" => {
            record.status = GoalStatus::Pending;
            record.lease_until_ms = None;
            record.next_retry_at_ms = None;
            record.needs_user_question = None;
            record
                .progress_notes
                .push("Resumed via goal control".into());
        }
        "cancel" | "stop" => {
            record.status = GoalStatus::Failed;
            record.lease_until_ms = None;
            record
                .progress_notes
                .push("Cancelled via goal control".into());
            cancelled = true;
        }
        "complete" | "finish" => {
            record.status = GoalStatus::Completed;
            record.lease_until_ms = None;
            record.accepted = true;
            record
                .progress_notes
                .push("Completed via goal control".into());
        }
        other => {
            return (
                400,
                json!({
                    "ok": false,
                    "error": "unknown_goal_action",
                    "action": other,
                    "source_host_id": host_id
                }),
            );
        }
    }
    record.updated_at_ms = now;

    let control_state = if cancelled {
        "cancelled"
    } else if action.eq_ignore_ascii_case("schedule") {
        "scheduled"
    } else {
        match record.status {
            GoalStatus::Pending => "pending",
            GoalStatus::Running => "running",
            GoalStatus::Paused => "paused",
            GoalStatus::Completed => "completed",
            GoalStatus::Failed => "failed",
        }
    };
    let prev_rev = existing_kv
        .as_ref()
        .and_then(|g| g.get("revision").and_then(|v| v.as_u64()))
        .unwrap_or(0);
    let goal_revision = prev_rev.saturating_add(1);
    let control_token = existing_kv
        .as_ref()
        .and_then(|g| {
            g.get("control_token")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
        })
        .unwrap_or_else(new_id);
    let constraints: Vec<String> = body
        .get("constraints")
        .or_else(|| control_obj.and_then(|c| c.get("constraints")))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_else(|| {
            existing_kv
                .as_ref()
                .and_then(|g| g.get("constraints").and_then(|v| v.as_array()))
                .map(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default()
        });
    let mut goal_json = serde_json::to_value(&record).unwrap_or_else(|_| json!({}));
    if let Some(obj) = goal_json.as_object_mut() {
        obj.insert(
            "owns_record".into(),
            json!(
                original.is_none()
                    || existing_kv
                        .as_ref()
                        .is_some_and(|g| g["owns_record"] == true)
            ),
        );
        obj.insert("conversationId".into(), json!(conv_id));
        obj.insert("conversation_id".into(), json!(conv_id));
        obj.insert("description".into(), json!(record.objective));
        obj.insert("controlState".into(), json!(control_state));
        obj.insert("cancelled".into(), json!(cancelled));
        obj.insert("revision".into(), json!(goal_revision));
        obj.insert("control_token".into(), json!(control_token));
        obj.insert("constraints".into(), json!(constraints));
        obj.insert(
            "next_wake_at_epoch_ms".into(),
            wake_at_epoch_ms.map(|w| json!(w)).unwrap_or(Value::Null),
        );
        obj.insert(
            "updatedAt".into(),
            json!(ms_to_rfc3339(record.updated_at_ms)),
        );
    }

    let operation_id = body
        .get("operationId")
        .or_else(|| body.get("operation_id"))
        .or_else(|| {
            control_obj.and_then(|c| c.get("operationId").or_else(|| c.get("operation_id")))
        })
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let cmd_bytes = serde_json::to_vec(control_obj.unwrap_or(body)).unwrap_or_default();
    let command_sha256 = sha256_hex(&cmd_bytes);
    let ops_key = format!("conv_goal_ops:{conv_id}");
    let saved = store.with_write_tx(|tx| {
        if tx.get_kv(&tombstone_key)?.is_some() || tx.get_kv(&key)? != existing_kv || tx.get_module_record::<ExtendedGoalRecord>("goal", &record.id)? != original {
            return Ok(false);
        }
        tx.put_module_record("goal", &record.id, &record)?;
        tx.set_kv(&key, &goal_json)?;
        let mut operations = tx.get_kv(&ops_key)?.unwrap_or_else(|| json!({}));
        operations[&operation_id] = json!({"command_sha256":command_sha256,"goal_revision":goal_revision,"rejection":null});
        tx.set_kv(&ops_key, &operations)?;
        tx.append_event(conv_id, "goal_updated", json!({
            "action":action,"goal_id":record.id,"status":control_state,"title":record.title,"operation_id":operation_id
        }), 50_000)?;
        Ok(true)
    });
    match saved {
        Ok(true) => {}
        Ok(false) => return (409, json!({"error":"goal_revision_conflict"})),
        Err(err) => return (500, json!({"error":err.to_string()})),
    }
    let goal_projection = build_goal_projection(store, conv_id, &goal_json);

    // If caller asked to "run"/"start", trigger an immediate background GoalWorker turn when a route is configured.
    if matches!(action.to_ascii_lowercase().as_str(), "run" | "start") {
        let cfg = load_active_config(store);
        if let Ok(route) = resolve_model_route(&cfg) {
            if let Ok(caller) = crate::config::http_model_caller(300) {
                let suite_bg = Arc::clone(suite);
                let gid_bg = record.id.clone();
                let policy = EffectivePolicy::load(
                    &suite.workspace_root,
                    suite.user_home.as_deref(),
                    false,
                    Some(PermissionProfile::Cautious),
                    true,
                );
                let _ = std::thread::Builder::new()
                    .name(format!("nola-goal-run-{}", gid_bg.chars().take(8).collect::<String>()))
                    .spawn(move || {
                        let _ = GoalWorker::execute_goal(
                            &suite_bg,
                            Arc::new(caller),
                            route,
                            policy,
                            &gid_bg,
                            24,
                            Arc::new(AtomicBool::new(false)),
                        );
                    });
            }
        }
    }

    (
        200,
        json!({
            "ok": true,
            "source_host_id": host_id,
            "source_store_epoch": epoch,
            "conversationId": conv_id,
            "operationId": operation_id,
            "authoritative": true,
            "controlPending": false,
            "action": action,
            "goal": goal_json,
            "goalProjection": goal_projection
        }),
    )
}

pub(super) fn handle_conversation_recall(store: &Store, conv_id: &str, body: &Value) -> Value {
    let query = body
        .get("query")
        .or_else(|| body.get("q"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .unwrap_or("");
    let limit = body
        .get("limit")
        .and_then(|v| v.as_u64())
        .unwrap_or(20)
        .clamp(1, 200) as usize;
    let from_seq = body
        .get("from_seq")
        .or_else(|| body.get("fromSeq"))
        .and_then(|v| v.as_i64());

    let events = if let Some(seq) = from_seq {
        store
            .read_event_range(conv_id, seq, limit)
            .unwrap_or_default()
    } else if !query.is_empty() {
        let scope_opt = if body
            .get("allConversations")
            .or_else(|| body.get("all_conversations"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            None
        } else {
            Some(conv_id)
        };
        store
            .search_events_fts(scope_opt, query, limit)
            .unwrap_or_default()
    } else {
        store
            .read_event_range(conv_id, 0, limit)
            .unwrap_or_default()
    };

    let projected: Vec<Value> = events
        .into_iter()
        .map(|ev| {
            json!({
                "messageId": format!("msg-{}", ev.seq),
                "message_id": format!("msg-{}", ev.seq),
                "scope": ev.scope,
                "seq": ev.seq,
                "kind": ev.kind,
                "payload": ev.payload,
                "createdAtMs": ev.created_at_ms,
                "created_at_ms": ev.created_at_ms
            })
        })
        .collect();
    let count = projected.len();
    json!({
        "ok": true,
        "conversationId": conv_id,
        "query": query,
        "fromSeq": from_seq,
        "count": count,
        "matches": projected,
        "events": projected
    })
}

pub(super) fn collect_conversation_artifacts(store: &Store, conv_id: &str) -> Vec<Value> {
    let mut artifacts: Vec<Value> = Vec::new();
    for (idx, res) in collect_conversation_resources(store, conv_id)
        .into_iter()
        .enumerate()
    {
        let mut flat = serde_json::Map::new();
        if let Some(obj) = res.as_object() {
            for (k, v) in obj {
                flat.insert(k.clone(), v.clone());
            }
        }
        let id = flat
            .get("id")
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("res-{idx}"));
        let title = flat
            .get("title")
            .or_else(|| flat.get("name"))
            .or_else(|| flat.get("filename"))
            .or_else(|| flat.get("path"))
            .and_then(|v| v.as_str())
            .map(ToString::to_string)
            .unwrap_or_else(|| id.clone());
        let created_ms = flat
            .get("createdAtMs")
            .or_else(|| flat.get("created_at_ms"))
            .and_then(|v| v.as_i64())
            .unwrap_or_else(now_ms);
        flat.insert("id".into(), json!(id));
        flat.insert("title".into(), json!(title));
        flat.insert("kind".into(), json!("attachment"));
        flat.insert("source".into(), json!("conversation_resource"));
        flat.insert("createdAtMs".into(), json!(created_ms));
        flat.insert("created_at_ms".into(), json!(created_ms));
        artifacts.push(Value::Object(flat));
    }
    for snap in list_conversation_surfaces(store, conv_id) {
        if let Ok(v) = serde_json::to_value(&snap) {
            let title = v
                .pointer("/document/title")
                .or_else(|| v.get("title"))
                .and_then(|x| x.as_str())
                .unwrap_or(&snap.identity.surface_id)
                .to_string();
            let created_ms = now_ms();
            artifacts.push(json!({
                "id": snap.identity.surface_id,
                "title": title,
                "kind": "ui_surface",
                "createdAtMs": created_ms,
                "created_at_ms": created_ms,
                "snapshot": v
            }));
        }
    }
    if let Ok(EventPage::Events(events)) = store.events_after(conv_id, 0, 1000) {
        for ev in events {
            if let Some(arr) = ev
                .payload
                .get("output_artifacts")
                .and_then(|v| v.as_array())
            {
                for (aidx, art) in arr.iter().enumerate() {
                    let mut flat = serde_json::Map::new();
                    if let Some(obj) = art.as_object() {
                        for (k, v) in obj {
                            flat.insert(k.clone(), v.clone());
                        }
                    } else if let Some(s) = art.as_str() {
                        flat.insert("content".into(), json!(s));
                    }
                    flat.entry("id".to_string())
                        .or_insert_with(|| json!(format!("art-{}-{aidx}", ev.seq)));
                    let default_title = flat
                        .get("title")
                        .or_else(|| flat.get("name"))
                        .or_else(|| flat.get("path"))
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                        .unwrap_or_else(|| format!("Artifact {}", ev.seq));
                    flat.entry("title".to_string())
                        .or_insert_with(|| json!(default_title));
                    flat.entry("kind".to_string())
                        .or_insert_with(|| json!("tool_output_artifact"));
                    flat.insert("seq".into(), json!(ev.seq));
                    flat.insert("messageId".into(), json!(format!("msg-{}", ev.seq)));
                    flat.insert("createdAtMs".into(), json!(ev.created_at_ms));
                    flat.insert("created_at_ms".into(), json!(ev.created_at_ms));
                    artifacts.push(Value::Object(flat));
                }
            }
            if ev.kind == "tool_finished" || ev.kind == "file_modified" {
                if let Some(path) = ev.payload.get("path").and_then(|v| v.as_str()) {
                    artifacts.push(json!({
                        "id": format!("file-{}", ev.seq),
                        "title": path,
                        "kind": "file",
                        "seq": ev.seq,
                        "path": path,
                        "messageId": format!("msg-{}", ev.seq),
                        "createdAtMs": ev.created_at_ms,
                        "created_at_ms": ev.created_at_ms
                    }));
                }
            }
        }
    }
    artifacts
}

pub(super) fn handle_conversation_plan(store: &Store, conv_id: &str, body: &Value) -> (u16, Value) {
    let action = body
        .get("action")
        .or_else(|| body.get("operation"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase());
    let approve_req = action.as_deref() == Some("approve")
        || body
            .get("approve")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
    if approve_req {
        return match approve_agent_plan(store, conv_id) {
            Ok(plan) => {
                let plan_mode_now = is_plan_mode(store, conv_id);
                crate::runtime_state::sync_control_state_after_legacy_write(
                    store,
                    &crate::shared_conversation_runtime(),
                    conv_id,
                    None,
                    None,
                    None,
                    Some(plan_mode_now),
                );
                let _ = store.append_event(conv_id, "plan_approved", json!({"plan": plan}), 50_000);
                (
                    200,
                    json!({
                        "ok": true,
                        "approved": true,
                        "conversationId": conv_id,
                        "planMode": plan_mode_now,
                        "plan": plan
                    }),
                )
            }
            Err(e) => (
                404,
                json!({
                    "ok": false,
                    "error": "plan_approval_failed",
                    "message": e,
                    "conversationId": conv_id
                }),
            ),
        };
    }

    if action.as_deref() == Some("reject") {
        let feedback = body
            .get("feedback")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let mut plan_val = store
            .get_kv(&format!("plan:{conv_id}"))
            .ok()
            .flatten()
            .filter(|v| v.is_object())
            .unwrap_or_else(|| json!({}));
        if let Some(obj) = plan_val.as_object_mut() {
            obj.insert("status".into(), json!("rejected"));
            obj.insert("updatedAt".into(), json!(Utc::now().to_rfc3339()));
            if let Some(fb) = feedback {
                obj.insert("feedback".into(), json!(fb));
            }
        }
        let _ = store.set_kv(&format!("plan:{conv_id}"), &plan_val);
        let _ = set_plan_mode(store, conv_id, false);
        crate::runtime_state::sync_control_state_after_legacy_write(
            store,
            &crate::shared_conversation_runtime(),
            conv_id,
            None,
            None,
            None,
            Some(false),
        );
        let _ = store.append_event(
            conv_id,
            "plan_rejected",
            json!({"plan": plan_val, "feedback": feedback}),
            50_000,
        );
        return (
            200,
            json!({
                "ok": true,
                "rejected": true,
                "conversationId": conv_id,
                "planMode": false,
                "plan": plan_val,
                "todos": load_session_todos(store, conv_id)
            }),
        );
    }

    if action.as_deref() == Some("clear") {
        let _ = store.set_kv(&format!("plan:{conv_id}"), &Value::Null);
        let _ = set_plan_mode(store, conv_id, false);
        crate::runtime_state::sync_control_state_after_legacy_write(
            store,
            &crate::shared_conversation_runtime(),
            conv_id,
            None,
            None,
            None,
            Some(false),
        );
        let _ = store.append_event(conv_id, "plan_cleared", json!({}), 50_000);
        return (
            200,
            json!({
                "ok": true,
                "cleared": true,
                "conversationId": conv_id,
                "planMode": false,
                "plan": Value::Null,
                "todos": load_session_todos(store, conv_id)
            }),
        );
    }

    let enabled_opt = body
        .get("enabled")
        .or_else(|| body.get("planMode"))
        .or_else(|| body.get("plan_mode"))
        .and_then(|v| v.as_bool())
        .or(match action.as_deref() {
            Some("enter") | Some("enable") | Some("on") => Some(true),
            Some("exit") | Some("disable") | Some("off") => Some(false),
            _ => None,
        });

    if let Some(enabled) = enabled_opt {
        if let Err(e) = set_plan_mode(store, conv_id, enabled) {
            return (500, json!({"ok": false, "error": e.to_string()}));
        }
        crate::runtime_state::sync_control_state_after_legacy_write(
            store,
            &crate::shared_conversation_runtime(),
            conv_id,
            None,
            None,
            None,
            Some(enabled),
        );
        let _ = store.append_event(
            conv_id,
            "plan_mode_updated",
            json!({"enabled": enabled}),
            50_000,
        );
    }

    (
        200,
        json!({
            "ok": true,
            "conversationId": conv_id,
            "planMode": is_plan_mode(store, conv_id),
            "plan": load_session_plan(store, conv_id),
            "todos": load_session_todos(store, conv_id)
        }),
    )
}

pub(super) fn handle_auxiliary_dispatch(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    auxiliary_ops: &Mutex<BTreeMap<String, Value>>,
    host_id: &str,
    action: &str,
    body: &Value,
) -> (u16, Value) {
    if let Some(exp) = body
        .get("expected_host_id")
        .or_else(|| body.get("expectedHostId"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        if exp != host_id {
            return (
                409,
                json!({
                    "ok": false,
                    "error": "host_identity_mismatch",
                    "source_host_id": host_id
                }),
            );
        }
    }
    let epoch = ensure_source_store_epoch(store);
    let op_id = body
        .get("operation_id")
        .or_else(|| body.get("operationId"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let attempt_id = body
        .get("attempt_id")
        .or_else(|| body.get("attemptId"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("{op_id}:physical"));

    let prev_env = auxiliary_ops
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&op_id)
        .cloned()
        .or_else(|| store.get_kv(&format!("aux_op:{op_id}")).ok().flatten());
    let scenario = body
        .get("scenario")
        .or_else(|| body.pointer("/operation/scenario"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            prev_env
                .as_ref()
                .and_then(|e| {
                    e.pointer("/receipt/operation/scenario")
                        .and_then(|v| v.as_str())
                })
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| "completion".to_string());
    let input_digest = body
        .get("input_digest")
        .or_else(|| body.pointer("/configuration/input_digest"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            body.get("input_json")
                .and_then(|v| v.as_str())
                .map(|s| sha256_hex(s.as_bytes()))
        })
        .or_else(|| {
            prev_env.as_ref().and_then(|e| {
                e.pointer("/receipt/operation/configuration/input_digest")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
            })
        })
        .unwrap_or_else(|| {
            let fallback = body
                .get("prompt")
                .or_else(|| body.get("content"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            sha256_hex(fallback.as_bytes())
        });
    let max_attempts = body
        .get("max_attempts")
        .or_else(|| body.pointer("/configuration/max_attempts"))
        .and_then(|v| v.as_i64())
        .or_else(|| {
            prev_env.as_ref().and_then(|e| {
                e.pointer("/receipt/operation/configuration/max_attempts")
                    .and_then(|v| v.as_i64())
            })
        })
        .unwrap_or(1)
        .max(1);
    let provider_str = body
        .pointer("/configuration/provider")
        .or_else(|| body.get("provider"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            body.get("profile_id")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(|p| {
                    if p.starts_with("configured:") {
                        p.to_string()
                    } else {
                        format!("configured:{p}")
                    }
                })
        })
        .or_else(|| {
            prev_env.as_ref().and_then(|e| {
                e.pointer("/receipt/operation/configuration/provider")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
            })
        })
        .unwrap_or_else(|| "configured:default".to_string());
    let configuration_revision = body
        .get("expected_profile_revision")
        .or_else(|| body.get("configuration_revision"))
        .or_else(|| body.pointer("/configuration/configuration_revision"))
        .or_else(|| body.get("revision"))
        .and_then(|v| v.as_u64())
        .or_else(|| {
            prev_env.as_ref().and_then(|e| {
                e.pointer("/receipt/operation/configuration/configuration_revision")
                    .and_then(|v| v.as_u64())
            })
        })
        .unwrap_or(1)
        .max(1);
    let maximum_duration_ms = body
        .get("maximum_duration_ms")
        .or_else(|| body.pointer("/configuration/maximum_duration_ms"))
        .and_then(|v| v.as_u64())
        .or_else(|| {
            prev_env.as_ref().and_then(|e| {
                e.pointer("/receipt/operation/configuration/maximum_duration_ms")
                    .and_then(|v| v.as_u64())
            })
        })
        .unwrap_or(300_000)
        .max(1_000);

    let make_receipt = |op_state: &str,
                        attempt_state: Option<&str>,
                        output: Option<&Value>,
                        error: Option<&str>|
     -> Value {
        let attempt_obj = match attempt_state {
            Some(st) => json!({
                "id": attempt_id,
                "operation_id": op_id,
                "state": st,
                "output": output.cloned().unwrap_or(Value::Null),
                "error": error
            }),
            None => Value::Null,
        };
        json!({
            "dispatch_permitted": false,
            "operation": {
                "id": op_id,
                "attempt_id": attempt_id,
                "scenario": scenario,
                "state": op_state,
                "revision": now_ms(),
                "owner": {
                    "kind": "source_authority",
                    "source_host_id": host_id
                },
                "configuration": {
                    "provider": provider_str,
                    "configuration_revision": configuration_revision,
                    "maximum_duration_ms": maximum_duration_ms,
                    "input_digest": input_digest,
                    "max_attempts": max_attempts
                },
                "output": output.cloned().unwrap_or(Value::Null),
                "error": error
            },
            "attempt": attempt_obj
        })
    };

    match action {
        "prepare" => {
            let cfg = load_active_config(store);
            let (conn_id, model_id, profile_id) = cfg
                .llm
                .default_model
                .as_ref()
                .map(|d| {
                    (
                        d.connection.clone(),
                        d.model.clone(),
                        format!("{}:{}", d.connection, d.model),
                    )
                })
                .unwrap_or_else(|| {
                    (
                        "default".into(),
                        "unconfigured".into(),
                        "default:unconfigured".into(),
                    )
                });
            (
                200,
                json!({
                    "ok": true,
                    "source_host_id": host_id,
                    "source_store_epoch": epoch,
                    "profile_id": profile_id,
                    "connection_id": conn_id,
                    "model_id": model_id,
                    "revision": 1,
                    "ready": model_id != "unconfigured"
                }),
            )
        }
        "admit" => {
            let receipt = make_receipt("ready", None, None, None);
            let envelope = json!({
                "ok": true,
                "source_host_id": host_id,
                "source_store_epoch": epoch,
                "operation_id": op_id,
                "attempt_id": attempt_id,
                "receipt": receipt
            });
            auxiliary_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op_id.clone(), envelope.clone());
            let _ = store.set_kv(&format!("aux_op:{op_id}"), &envelope);
            (200, envelope)
        }
        "inspect" => match prev_env {
            Some(env) => (200, env),
            None => (
                404,
                json!({
                    "ok": false,
                    "error": "auxiliary_operation_not_found",
                    "source_host_id": host_id,
                    "operation_id": op_id,
                    "attempt_id": attempt_id
                }),
            ),
        },
        "cancel" => {
            let receipt = make_receipt("cancelled", None, None, None);
            let envelope = json!({
                "ok": true,
                "cancelled": true,
                "source_host_id": host_id,
                "source_store_epoch": epoch,
                "operation_id": op_id,
                "attempt_id": attempt_id,
                "receipt": receipt
            });
            auxiliary_ops
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(op_id.clone(), envelope.clone());
            let _ = store.set_kv(&format!("aux_op:{op_id}"), &envelope);
            (200, envelope)
        }
        "invoke" => {
            let cfg = load_active_config(store);
            let route = match resolve_model_route(&cfg) {
                Ok(r) => r,
                Err(e) => {
                    let receipt = make_receipt("failed", Some("failed"), None, Some(&e));
                    let env = json!({
                        "ok": false,
                        "error": e,
                        "source_host_id": host_id,
                        "source_store_epoch": epoch,
                        "operation_id": op_id,
                        "attempt_id": attempt_id,
                        "receipt": receipt
                    });
                    auxiliary_ops
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(op_id.clone(), env.clone());
                    let _ = store.set_kv(&format!("aux_op:{op_id}"), &env);
                    return (400, env);
                }
            };
            let prompt = body
                .get("prompt")
                .or_else(|| body.get("content"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| {
                    body.get("input_json")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                })
                .or_else(|| {
                    body.get("input")
                        .and_then(|v| serde_json::to_string(v).ok())
                })
                .unwrap_or_default();

            let room_id = body
                .get("room_id")
                .or_else(|| body.get("roomId"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let expert_id = body
                .get("expert_id")
                .or_else(|| body.get("expertId"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());

            let caller: Arc<dyn ModelCaller> = match crate::config::http_model_caller(120) {
                Ok(c) => Arc::new(c),
                Err(e) => {
                    let msg = e.to_string();
                    let receipt = make_receipt("failed", Some("failed"), None, Some(&msg));
                    return (
                        500,
                        json!({
                            "ok": false,
                            "error": msg,
                            "source_host_id": host_id,
                            "operation_id": op_id,
                            "attempt_id": attempt_id,
                            "receipt": receipt
                        }),
                    );
                }
            };

            let run_result: Result<Value, String> = if let Some(rid) = room_id {
                let policy = EffectivePolicy::load(
                    &suite.workspace_root,
                    suite.user_home.as_deref(),
                    false,
                    Some(PermissionProfile::Cautious),
                    true,
                );
                RoomRuntime::send_message_with_parallel(
                    suite, caller, route, policy, rid, &prompt, expert_id, true,
                )
                .map(|replies| {
                    let text = replies
                        .iter()
                        .filter_map(|r| r.get("content").and_then(|v| v.as_str()))
                        .collect::<Vec<_>>()
                        .join("\n\n");
                    json!({
                        "text": text,
                        "content": text,
                        "replies": replies,
                        "finish_reason": "stop",
                        "has_tool_calls": false
                    })
                })
            } else {
                let req_body = nola_types::StructuredModelRequest {
                    frozen_system_prefix: vec![FrozenSystemBlock {
                        id: "auxiliary".into(),
                        text: "You are a concise Nola auxiliary completion worker.".into(),
                    }],
                    prefix_stable_tools: Vec::new(),
                    history: vec![nola_types::HistoryMessage::User {
                        content: prompt,
                        media: Vec::new(),
                    }],
                    ephemeral_tail_reminders: Vec::new(),
                    max_output_tokens: 2048,
                    json_schema: None,
                };
                caller
                    .call(&route, &req_body, false, &mut |_| {})
                    .map(|resp| {
                        json!({
                            "text": resp.content,
                            "content": resp.content,
                            "finish_reason": "stop",
                            "has_tool_calls": !resp.tool_calls.is_empty(),
                            "usage": resp.usage
                        })
                    })
                    .map_err(|e| e.to_string())
            };

            match run_result {
                Ok(output) => {
                    let receipt = make_receipt("succeeded", Some("succeeded"), Some(&output), None);
                    let env = json!({
                        "ok": true,
                        "source_host_id": host_id,
                        "source_store_epoch": epoch,
                        "operation_id": op_id,
                        "attempt_id": attempt_id,
                        "receipt": receipt,
                        "output": output,
                        "finish_reason": output.get("finish_reason").cloned().unwrap_or_else(|| json!("stop")),
                        "has_tool_calls": output.get("has_tool_calls").cloned().unwrap_or(Value::Bool(false))
                    });
                    auxiliary_ops
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(op_id.clone(), env.clone());
                    let _ = store.set_kv(&format!("aux_op:{op_id}"), &env);
                    (200, env)
                }
                Err(e) => {
                    let receipt = make_receipt("failed", Some("failed"), None, Some(&e));
                    let env = json!({
                        "ok": false,
                        "error": e,
                        "source_host_id": host_id,
                        "source_store_epoch": epoch,
                        "operation_id": op_id,
                        "attempt_id": attempt_id,
                        "receipt": receipt
                    });
                    auxiliary_ops
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(op_id.clone(), env.clone());
                    let _ = store.set_kv(&format!("aux_op:{op_id}"), &env);
                    (502, env)
                }
            }
        }
        other => (
            400,
            json!({"ok": false, "error": "unknown_auxiliary_action", "action": other}),
        ),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch_selected_experts_parallel(
    suite: &Arc<ModulesSuite>,
    caller: Arc<dyn ModelCaller>,
    route: nola_types::ModelRouteConfig,
    policy: EffectivePolicy,
    workspace_root: &Path,
    conversation_id: &str,
    requested_room_id: Option<&str>,
    selected_expert_ids: &[String],
    prompt: &str,
    cancel: Arc<AtomicBool>,
) -> Result<(String, Vec<Value>), String> {
    let builtins = built_in_role_templates();
    let mut participant_ids: Vec<String> = Vec::new();
    let mut mention_names: Vec<String> = Vec::new();
    let now = now_ms();

    for raw_eid in selected_expert_ids {
        if let Some((exp, _)) = nola_engine::subagents::find_callable_expert(&suite.store, raw_eid)? {
            if !participant_ids.contains(&exp.id) {
                participant_ids.push(exp.id.clone());
                mention_names.push(exp.name.clone());
            }
        } else if let Some(tpl) = builtins.iter().find(|t| {
            t.get("id").and_then(|v| v.as_str()) == Some(raw_eid.as_str())
                || t.get("name")
                    .and_then(|v| v.as_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(raw_eid))
        }) {
            let id = tpl
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or(raw_eid)
                .to_string();
            let name = tpl
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or(&id)
                .to_string();
            let role = tpl
                .get("role")
                .and_then(|v| v.as_str())
                .unwrap_or("Expert")
                .to_string();
            let system_prompt = tpl
                .get("system_prompt")
                .and_then(|v| v.as_str())
                .unwrap_or("You are a helpful domain expert.")
                .to_string();
            let peer = ExpertPeer {
                id: id.clone(),
                name: name.clone(),
                role,
                system_prompt,
                model_override: None,
                allowed_tools: Vec::new(),
                updated_at_ms: now,
            };
            suite.upsert_record("expert_peer", &peer.id, &peer).map_err(|e| e.to_string())?;
            if !participant_ids.contains(&id) {
                participant_ids.push(id);
                mention_names.push(name);
            }
        } else {
            return Err(format!("expert '{raw_eid}' not found"));
        }
    }

    if participant_ids.is_empty() {
        return Err("no matching expert peers found for selectedExperts".into());
    }

    if workspace_root
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!(
            "workspace '{}' contains forbidden parent traversal",
            workspace_root.display()
        ));
    }
    let canonical_ws = std::fs::canonicalize(workspace_root).map_err(|_| {
        format!(
            "workspace '{}' does not exist or cannot be resolved",
            workspace_root.display()
        )
    })?;
    if !canonical_ws.is_dir() {
        return Err(format!(
            "workspace '{}' is not a directory",
            workspace_root.display()
        ));
    }

    let room_id = requested_room_id
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("conv-room-{conversation_id}"));
    let mut room = suite
        .get_record::<AgentRoom>("agent_room", &room_id)
        .ok()
        .flatten()
        .unwrap_or_else(|| AgentRoom {
            id: room_id.clone(),
            name: format!("Conversation {conversation_id}"),
            workspace_root: canonical_ws.display().to_string(),
            participant_expert_ids: participant_ids.clone(),
            session_id: conversation_id.to_string(),
            created_at_ms: now,
            updated_at_ms: now,
        });
    room.participant_expert_ids = participant_ids.clone();
    room.session_id = conversation_id.to_string();
    room.workspace_root = canonical_ws.display().to_string();
    room.updated_at_ms = now;
    suite
        .upsert_record("agent_room", &room.id, &room)
        .map_err(|e| e.to_string())?;

    let target_recipient = if participant_ids.len() == 1 {
        mention_names.first().map(String::as_str)
    } else {
        None
    };

    let replies = RoomRuntime::send_message_with_parallel_cancellable(
        suite,
        caller,
        route,
        policy,
        &room.id,
        prompt,
        target_recipient,
        true,
        cancel,
    )?;
    Ok((room.id, replies))
}

pub(super) fn list_workspace_checkpoints(suite: &ModulesSuite, ws_root: &Path) -> Vec<Value> {
    let mut checkpoints: Vec<Value> = suite
        .list_records("workspace_checkpoint")
        .unwrap_or_default();
    let mut seen: std::collections::HashSet<String> = checkpoints
        .iter()
        .filter_map(|v| v.get("id").and_then(|s| s.as_str()).map(ToString::to_string))
        .collect();
    for cp in nola_tools::CheckpointManager::default().list_in(ws_root) {
        let id_opt = cp.get("id").and_then(|s| s.as_str()).map(ToString::to_string);
        if let Some(ref id) = id_opt {
            if !seen.insert(id.clone()) {
                continue;
            }
        }
        checkpoints.push(cp);
    }
    checkpoints
}

pub(super) fn safe_git_stash_pop_nola_undo(ws_root: &Path) -> Result<String, (u16, String)> {
    let list_out = Command::new("git")
        .args(["stash", "list", "-n", "1", "--format=%s"])
        .current_dir(ws_root)
        .output()
        .map_err(|e| (500, e.to_string()))?;
    if !list_out.status.success() {
        return Err((400, String::from_utf8_lossy(&list_out.stderr).into_owned()));
    }
    let top_subject = String::from_utf8_lossy(&list_out.stdout).trim().to_string();
    if !top_subject.contains("nola-v2-undo") {
        return Err((
            400,
            "refusing git stash pop: top stash entry does not have nola-v2-undo marker".into(),
        ));
    }
    let pop_out = Command::new("git")
        .args(["stash", "pop"])
        .current_dir(ws_root)
        .output()
        .map_err(|e| (500, e.to_string()))?;
    if pop_out.status.success() {
        Ok(String::from_utf8_lossy(&pop_out.stdout).into_owned())
    } else {
        Err((400, String::from_utf8_lossy(&pop_out.stderr).into_owned()))
    }
}
