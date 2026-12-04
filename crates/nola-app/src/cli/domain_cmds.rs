// SPDX-License-Identifier: Apache-2.0
//! Domain CLI subcommand handlers: MCP, skills, memory, goals, sessions, modules, rooms, scheduler, update, wiki.

use super::*;

pub(super) fn handle_mcp_cmd(
    store: &Store,
    workspace: &Path,
    db_path: &Path,
    args: &[String],
    json_mode: bool,
) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let servers = effective_mcp_servers(store, workspace).map_err(|e| e.to_string())?;
            let redacted: Vec<Value> = servers
                .into_iter()
                .map(|s| {
                    let mut val = serde_json::to_value(&s).unwrap_or_else(|_| json!({}));
                    if let Some(obj) = val.as_object_mut() {
                        let red_env: serde_json::Map<String, Value> = s
                            .env
                            .keys()
                            .map(|k| (k.clone(), json!("<redacted>")))
                            .collect();
                        let red_headers: serde_json::Map<String, Value> = s
                            .headers
                            .keys()
                            .map(|k| (k.clone(), json!("<redacted>")))
                            .collect();
                        obj.insert("env".into(), Value::Object(red_env));
                        obj.insert("headers".into(), Value::Object(red_headers));
                    }
                    val
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&redacted).unwrap());
            Ok(0)
        }
        Some("add") => {
            let id = args
                .get(1)
                .ok_or("usage: nola mcp add <id> --transport <stdio|http|sse> [--command <cmd> | --url <url>]")?;
            let mut transport = McpTransport::Stdio;
            let mut name = id.clone();
            let mut command: Option<String> = None;
            let mut cmd_args: Vec<String> = Vec::new();
            let mut env: BTreeMap<String, String> = BTreeMap::new();
            let mut url: Option<String> = None;
            let mut enabled = true;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--transport" => {
                        i += 1;
                        let t = args.get(i).ok_or("--transport requires stdio|http|sse")?;
                        transport = match t.trim().to_ascii_lowercase().as_str() {
                            "stdio" => McpTransport::Stdio,
                            "http" | "streamable_http" | "streamable-http" => {
                                McpTransport::StreamableHttp
                            }
                            "sse" | "server_sent_events" | "server-sent-events" => {
                                McpTransport::ServerSentEvents
                            }
                            other => {
                                return Err(format!(
                                    "invalid --transport '{other}' (expected stdio|http|sse)"
                                ));
                            }
                        };
                    }
                    "--name" => {
                        i += 1;
                        name = args.get(i).ok_or("--name requires a value")?.clone();
                    }
                    "--command" => {
                        i += 1;
                        command = Some(args.get(i).ok_or("--command requires a value")?.clone());
                    }
                    "--arg" => {
                        i += 1;
                        cmd_args.push(args.get(i).ok_or("--arg requires a value")?.clone());
                    }
                    "--env" => {
                        i += 1;
                        let raw = args.get(i).ok_or("--env requires KEY=VALUE")?;
                        let (k, v) = raw
                            .split_once('=')
                            .filter(|(k, _)| !k.trim().is_empty())
                            .ok_or_else(|| format!("invalid --env '{raw}' (expected KEY=VALUE)"))?;
                        env.insert(k.trim().to_string(), v.to_string());
                    }
                    "--url" => {
                        i += 1;
                        url = Some(args.get(i).ok_or("--url requires a URL")?.clone());
                    }
                    "--disabled" => enabled = false,
                    other => return Err(format!("unknown mcp add option '{other}'")),
                }
                i += 1;
            }
            if transport == McpTransport::Stdio && command.is_none() {
                return Err("stdio MCP server requires --command <cmd>".into());
            }
            if transport != McpTransport::Stdio && url.is_none() {
                return Err("http/sse MCP server requires --url <url>".into());
            }
            let cfg = McpServerConfig {
                id: id.clone(),
                name,
                transport,
                enabled,
                command,
                args: cmd_args,
                env,
                url,
                headers: BTreeMap::new(),
                oauth_client_id: None,
                oauth_scopes: Vec::new(),
            };
            store.upsert_mcp_server(&cfg).map_err(|e| e.to_string())?;
            let mut redacted = cfg.clone();
            for val in redacted.env.values_mut() {
                if !val.is_empty() {
                    *val = "[REDACTED]".to_string();
                }
            }
            for val in redacted.headers.values_mut() {
                if !val.is_empty() {
                    *val = "[REDACTED]".to_string();
                }
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"ok": true, "server": redacted})).unwrap()
            );
            Ok(0)
        }
        Some("remove") | Some("delete") => {
            let id = args.get(1).ok_or("usage: nola mcp remove <id>")?;
            let deleted = store.delete_mcp_server(id).map_err(|e| e.to_string())?;
            println!("{}", json!({"ok": true, "deleted": deleted, "id": id}));
            Ok(0)
        }
        Some("auth") => {
            let server_id = args
                .get(1)
                .ok_or("usage: nola mcp auth <server_id> [--status] [--timeout <secs>]")?;
            let mut status_only = false;
            let mut custom_timeout: Option<Duration> = None;
            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--status" => status_only = true,
                    "--timeout" => {
                        i += 1;
                        let secs: u64 = args
                            .get(i)
                            .ok_or("--timeout requires seconds")?
                            .parse()
                            .map_err(|_| "--timeout must be an integer number of seconds")?;
                        custom_timeout = Some(Duration::from_secs(secs.max(1)));
                    }
                    other => return Err(format!("unknown mcp auth option '{other}'")),
                }
                i += 1;
            }
            let vault =
                Arc::new(Vault::open(default_vault_path(db_path)).map_err(|e| e.to_string())?);
            if status_only {
                let mgr = McpManager::new(Some(Arc::clone(&vault)));
                let token_info = mgr
                    .oauth()
                    .and_then(|o| o.load_tokens(server_id).ok().flatten());
                println!(
                    "{}",
                    json!({
                        "server_id": server_id,
                        "authenticated": token_info.is_some(),
                        "token_endpoint": token_info.as_ref().map(|t| t.token_endpoint.as_str()),
                        "expires_at_ms": token_info.and_then(|t| t.expires_at_ms)
                    })
                );
                return Ok(0);
            }
            let servers = effective_mcp_servers(store, workspace).map_err(|e| e.to_string())?;
            let server = servers
                .into_iter()
                .find(|s| s.id == *server_id)
                .ok_or_else(|| format!("MCP server '{server_id}' not found"))?;
            let server_url = server
                .url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    format!("MCP server '{server_id}' has no HTTP/SSE URL configured for OAuth")
                })?;

            let on_auth_url = |auth_url: &str| {
                if json_mode {
                    emit_compact_json_line(&json!({
                        "event": "authorization_url",
                        "server_id": server_id,
                        "authorization_url": auth_url
                    }));
                } else {
                    eprintln!(
                        "Open this URL in your browser to authorize MCP server '{server_id}':\n{auth_url}"
                    );
                    let _ = io::stderr().flush();
                }
            };
            let tokens = if server.oauth_client_id.is_none()
                && server.oauth_scopes.is_empty()
                && custom_timeout.is_none()
            {
                nola_mcp::run_interactive_oauth_flow(server_id, server_url, vault, on_auth_url)
                    .map_err(|e| e.to_string())?
            } else {
                nola_mcp::run_interactive_oauth_flow_with_options(
                    server_id,
                    server_url,
                    vault,
                    server.oauth_client_id.as_deref(),
                    &server.oauth_scopes,
                    custom_timeout.unwrap_or(nola_mcp::DEFAULT_OAUTH_CALLBACK_TIMEOUT),
                    on_auth_url,
                )
                .map_err(|e| e.to_string())?
            };
            println!(
                "{}",
                json!({
                    "ok": true,
                    "server_id": server_id,
                    "authenticated": true,
                    "token_endpoint": tokens.token_endpoint,
                    "client_id": tokens.client_id,
                    "expires_at_ms": tokens.expires_at_ms
                })
            );
            Ok(0)
        }
        Some(other) => Err(format!(
            "unknown mcp subcommand '{other}' (expected list|add|remove|auth)"
        )),
    }
}

pub(super) fn handle_skills_cmd(store: &Store, suite: &ModulesSuite, args: &[String]) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let skills = discover_skills_detailed(
                Some(store),
                &suite.workspace_root,
                suite.user_home.as_deref(),
            );
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"skills": skills})).unwrap()
            );
            Ok(0)
        }
        Some("find") => {
            let query = args
                .get(1)
                .ok_or("usage: nola skills find <query>")?
                .to_ascii_lowercase();
            let skills: Vec<Value> = discover_skills_detailed(
                Some(store),
                &suite.workspace_root,
                suite.user_home.as_deref(),
            )
            .into_iter()
            .filter(|s| {
                let hay = format!(
                    "{} {} {}",
                    s["name"].as_str().unwrap_or(""),
                    s["description"].as_str().unwrap_or(""),
                    s["body"].as_str().unwrap_or("")
                )
                .to_ascii_lowercase();
                hay.contains(&query)
            })
            .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"query": query, "skills": skills})).unwrap()
            );
            Ok(0)
        }
        Some("install") => {
            let spec = args
                .get(1)
                .ok_or("usage: nola skills install <owner/repo | https://github.com/...>")?;
            let skills_dir = suite.workspace_root.join(".nola/skills");
            let pkg = prepare_github_skill_package(spec, &skills_dir)?;
            let mut registry = ToolRegistry::default();
            nola_modules::skills::register_tools(&Arc::new(suite.clone()), &mut registry);
            let mut ctx = ToolContext::new(&suite.workspace_root);
            ctx.network_allowed = !load_active_config(store)
                .network_policy
                .as_deref()
                .is_some_and(|policy| policy.eq_ignore_ascii_case("deny"));
            let result = registry.execute(
                "github_skill",
                &ctx,
                json!({
                    "action": "install", "repo": pkg["repo"], "skill_path": pkg["skill_path"],
                    "name": pkg["name"], "branch": pkg["branch"]
                }),
            );
            if result.is_error {
                return Err(result.payload.ui_summary().to_owned());
            }
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true, "installed": true, "package": pkg
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("enable") => {
            let name = args.get(1).ok_or("usage: nola skills enable <name>")?;
            set_skill_enabled(store, name, true).map_err(|e| e.to_string())?;
            println!("{}", json!({"ok": true, "name": name, "enabled": true}));
            Ok(0)
        }
        Some("disable") => {
            let name = args.get(1).ok_or("usage: nola skills disable <name>")?;
            set_skill_enabled(store, name, false).map_err(|e| e.to_string())?;
            println!("{}", json!({"ok": true, "name": name, "enabled": false}));
            Ok(0)
        }
        Some(other) => Err(format!(
            "unknown skills subcommand '{other}' (expected list|find|install|enable|disable)"
        )),
    }
}

pub(super) fn parse_memory_cli_flags(
    is_revise: bool,
    tail: &[String],
) -> Result<(Option<String>, Option<Value>), String> {
    let mut explicit_id: Option<String> = None;
    let mut map = serde_json::Map::new();
    let mut tags: Vec<String> = Vec::new();
    let mut has_flags = false;
    let mut has_tags = false;

    let mut i = 0;
    while i < tail.len() {
        let arg = tail[i].as_str();
        let (flag, inline_val) = if let Some((f, v)) = arg.split_once('=') {
            (f, Some(v.to_string()))
        } else {
            (arg, None)
        };
        let take_value = |idx: &mut usize, name: &str| -> Result<String, String> {
            if let Some(v) = inline_val.clone() {
                return Ok(v);
            }
            *idx += 1;
            tail.get(*idx)
                .cloned()
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match flag {
            "--id" => {
                let v = take_value(&mut i, "--id")?;
                explicit_id = Some(v.clone());
                map.insert("id".into(), json!(v));
                has_flags = true;
            }
            "--title" => {
                let v = take_value(&mut i, "--title")?;
                map.insert("title".into(), json!(v));
                has_flags = true;
            }
            "--summary" => {
                let v = take_value(&mut i, "--summary")?;
                map.insert("summary".into(), json!(v));
                has_flags = true;
            }
            "--content" => {
                let v = take_value(&mut i, "--content")?;
                map.insert("content".into(), json!(v));
                has_flags = true;
            }
            "--kind" | "--category" => {
                let v = take_value(&mut i, flag)?;
                map.insert("kind".into(), json!(v));
                has_flags = true;
            }
            "--scope" => {
                let v = take_value(&mut i, "--scope")?;
                map.insert("scope".into(), json!(v));
                has_flags = true;
            }
            "--tags" => {
                let v = take_value(&mut i, "--tags")?;
                for part in v.split(',') {
                    let trimmed = part.trim();
                    if !trimmed.is_empty() {
                        tags.push(trimmed.to_string());
                    }
                }
                has_tags = true;
                has_flags = true;
            }
            "--tag" => {
                let v = take_value(&mut i, "--tag")?;
                let trimmed = v.trim();
                if !trimmed.is_empty() {
                    tags.push(trimmed.to_string());
                }
                has_tags = true;
                has_flags = true;
            }
            "--confidence" => {
                let v = take_value(&mut i, "--confidence")?;
                let n: f64 = v
                    .parse()
                    .map_err(|_| "--confidence must be a valid number".to_string())?;
                map.insert("confidence".into(), json!(n));
                has_flags = true;
            }
            "--importance" => {
                let v = take_value(&mut i, "--importance")?;
                let n: f64 = v
                    .parse()
                    .map_err(|_| "--importance must be a valid number".to_string())?;
                map.insert("importance".into(), json!(n));
                has_flags = true;
            }
            "--sensitivity" => {
                let v = take_value(&mut i, "--sensitivity")?;
                map.insert("sensitivity".into(), json!(v));
                has_flags = true;
            }
            "--expires-at" => {
                let v = take_value(&mut i, "--expires-at")?;
                map.insert("expires_at".into(), json!(v));
                has_flags = true;
            }
            "--source" => {
                let v = take_value(&mut i, "--source")?;
                map.insert("source".into(), json!(v));
                has_flags = true;
            }
            "--provenance-kind" => {
                let v = take_value(&mut i, "--provenance-kind")?;
                map.insert("provenance_kind".into(), json!(v));
                has_flags = true;
            }
            other if other.starts_with('-') => {
                return Err(format!("unknown memory flag '{other}'"));
            }
            positional => {
                if is_revise && explicit_id.is_none() {
                    explicit_id = Some(positional.to_string());
                } else {
                    return Err(format!("unexpected memory argument '{positional}'"));
                }
            }
        }
        i += 1;
    }

    if has_tags {
        map.insert("tags".into(), json!(tags));
    }
    Ok((explicit_id, has_flags.then_some(Value::Object(map))))
}

pub(super) fn handle_memory_cmd(store: &Store, args: &[String], lang: Option<&str>) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let items = store
                .search_memory("", None, 200)
                .map_err(|e| e.to_string())?;
            let records: Vec<Value> = items
                .iter()
                .map(|item| crate::web_api::memory_item_to_record_with_store(store, item))
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"records": records})).unwrap()
            );
            Ok(0)
        }
        Some("create") | Some("add") | Some("revise") => {
            let is_revise = args.first().map(String::as_str) == Some("revise");
            let usage = if is_revise {
                "usage: nola memory revise <id> [--title <title>] [--content <content>] [--summary <summary>] [--kind <kind>] [--scope <scope>] [--tags <a,b>] (or pipe JSON on stdin)"
            } else {
                "usage: nola memory create --title <title> --content <content> [--summary <summary>] [--kind <kind>] [--scope <scope>] [--tags <a,b>] [--id <id>] (or pipe JSON on stdin)"
            };
            let (explicit_id, flag_draft) = parse_memory_cli_flags(is_revise, &args[1..])?;
            let draft: Value = if let Some(d) = flag_draft {
                d
            } else {
                if io::stdin().is_terminal() {
                    return Err(usage.to_string());
                }
                let mut raw = String::new();
                io::stdin()
                    .read_to_string(&mut raw)
                    .map_err(|e| format!("failed to read memory JSON from stdin: {e}"))?;
                if raw.trim().is_empty() {
                    return Err(usage.to_string());
                }
                serde_json::from_str(raw.trim()).map_err(|e| format!("invalid memory JSON: {e}"))?
            };
            let ts = nola_types::now_ms();
            let id = explicit_id
                .or_else(|| {
                    draft
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                })
                .unwrap_or_else(new_id);
            let existing = if is_revise {
                Some(store.memory_by_id(&id).map_err(|e| e.to_string())?
                    .ok_or_else(|| crate::tui::memory_not_found(&id, lang))?)
            } else {
                None
            };
            let existing_parts = existing.as_ref().map(|m| {
                m.namespace
                    .split_once(':')
                    .map(|(s, k)| (s.to_string(), k.to_string()))
                    .unwrap_or_else(|| ("global".to_string(), m.namespace.clone()))
            });
            let scope = draft
                .get("scope")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| existing_parts.as_ref().map(|(s, _)| s.clone()))
                .unwrap_or_else(|| "global".to_string());
            let kind = draft
                .get("kind")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| existing_parts.as_ref().map(|(_, k)| k.clone()))
                .unwrap_or_else(|| "other".to_string());
            let content = draft
                .get("content")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| existing.as_ref().map(|m| m.content.clone()))
                .unwrap_or_default();
            let title = draft
                .get("summary")
                .or_else(|| draft.get("title"))
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .or_else(|| existing.as_ref().map(|m| m.title.clone()))
                .unwrap_or_else(|| kind.clone());
            let tags: Vec<String> = draft
                .get("tags")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .or_else(|| existing.as_ref().map(|m| m.tags.clone()))
                .unwrap_or_default();
            let created_at_ms = existing.as_ref().map(|m| m.created_at_ms).unwrap_or(ts);
            let item = nola_types::MemoryItem {
                id: id.clone(),
                namespace: format!("{scope}:{kind}"),
                title,
                content,
                tags,
                created_at_ms,
                updated_at_ms: existing.as_ref().map_or(ts, |m| ts.max(m.updated_at_ms.saturating_add(1))),
            };
            if let Some(original) = existing {
                if !store.revise_memory(&item, original.updated_at_ms).map_err(|e| e.to_string())? {
                    return Err(crate::tui::memory_revision_changed(lang));
                }
            } else {
                store.upsert_memory(&item).map_err(|e| e.to_string())?;
            }

            // Merge & persist extended memory metadata (`memory_meta:{id}`)
            let meta_key = format!("memory_meta:{id}");
            let mut meta = store
                .get_kv(&meta_key)
                .ok()
                .flatten()
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default();
            for field in [
                "confidence",
                "importance",
                "sensitivity",
                "expires_at",
                "source",
                "provenance_kind",
            ] {
                if let Some(val) = draft.get(field) {
                    if !val.is_null() {
                        meta.insert(field.to_string(), val.clone());
                    }
                }
            }
            if let Some(prov_kind) = draft
                .pointer("/provenance/kind")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
            {
                meta.entry("provenance_kind".to_string())
                    .or_insert_with(|| json!(prov_kind));
            }
            let mut supersedes: Vec<String> = meta
                .get("supersedes")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(draft_sup) = draft.get("supersedes").and_then(|v| v.as_array()) {
                for s in draft_sup.iter().filter_map(|v| v.as_str()) {
                    if !s.trim().is_empty() && !supersedes.iter().any(|x| x == s) {
                        supersedes.push(s.to_string());
                    }
                }
            }
            supersedes.retain(|other| other != &id);
            meta.remove("supersedes");
            if !supersedes.is_empty() {
                meta.insert("supersedes".into(), json!(supersedes));
            }
            let meta_val = Value::Object(meta);
            store.set_kv(&meta_key, &meta_val).map_err(|e| e.to_string())?;
            crate::web_api::persist_memory_v2_metadata(store, &id, &scope, &kind, &meta_val);

            let record = crate::web_api::memory_item_to_record_with_store(store, &item);
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({"record": record})).unwrap()
            );
            Ok(0)
        }
        Some("delete") => {
            let id = args.get(1).ok_or("usage: nola memory delete <id>")?;
            if !store.delete_memory(id).map_err(|e| e.to_string())? {
                return Err(crate::tui::memory_not_found(id, lang));
            }
            println!("{}", json!({"ok": true, "deleted": id}));
            Ok(0)
        }
        Some(other) => Err(format!("unknown memory subcommand '{other}'")),
    }
}

pub(super) fn handle_host_goal_control_request(
    store: &Store,
    suite: &ModulesSuite,
    req: &Value,
) -> Result<Value, String> {
    let payload = req.get("payload").unwrap_or(req);
    let goal_id = payload
        .get("goal_id")
        .or_else(|| payload.get("goalId"))
        .or_else(|| payload.get("id"))
        .or_else(|| req.get("goal_id"))
        .or_else(|| req.get("goalId"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "goal_control missing 'goal_id'".to_string())?;
    let action = payload
        .get("action")
        .or_else(|| req.get("action"))
        .and_then(|v| v.as_str())
        .unwrap_or("status")
        .trim()
        .to_ascii_lowercase();
    let ts = now_ms();
    let mut goal = suite
        .get_record::<ExtendedGoalRecord>("goal", goal_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("goal '{goal_id}' not found"))?;
    match action.as_str() {
        "start" | "resume" => {
            goal.status = GoalStatus::Running;
            goal.updated_at_ms = ts;
        }
        "pause" => {
            goal.status = GoalStatus::Paused;
            goal.updated_at_ms = ts;
        }
        "cancel" | "stop" => {
            goal.status = GoalStatus::Failed;
            goal.updated_at_ms = ts;
            let _ = store.set_kv(
                &format!("cancel_requested:goal_{goal_id}"),
                &json!({"requested_at_ms": ts, "action": "cancel"}),
            );
        }
        "schedule_resume" => {
            let resume_at = payload
                .get("resume_at_ms")
                .or_else(|| payload.get("scheduled_for_ms"))
                .or_else(|| req.get("resume_at_ms"))
                .and_then(|v| v.as_i64())
                .unwrap_or_else(|| ts + 60_000);
            goal.status = GoalStatus::Paused;
            goal.updated_at_ms = ts;
            let _ = store.set_kv(
                &format!("goal_scheduled_resume:{goal_id}"),
                &json!({"goal_id": goal_id, "resume_at_ms": resume_at, "scheduled_at_ms": ts}),
            );
        }
        other => {
            return Err(format!(
                "unsupported goal_control action '{other}' (expected start|pause|resume|cancel|schedule_resume)"
            ));
        }
    }
    suite
        .upsert_record("goal", goal_id, &goal)
        .map_err(|e| e.to_string())?;
    let status_str = match goal.status {
        GoalStatus::Pending => "pending",
        GoalStatus::Running => "running",
        GoalStatus::Paused => "paused",
        GoalStatus::Completed => "completed",
        GoalStatus::Failed => "failed",
    };
    Ok(json!({
        "ok": true,
        "operation": "goal_control",
        "goal_id": goal_id,
        "action": action,
        "status": status_str,
        "updated_at_ms": ts
    }))
}

pub(super) fn session_source_usage(store: &Store, id: &str) -> Vec<Value> {
    list_data_source_usage(store)
        .into_iter()
        .filter(|item| item["conversation_id"].as_str() == Some(id))
        .collect()
}

pub(super) fn handle_sessions_cmd(store: &Store, suite: &ModulesSuite, args: &[String], json_mode: bool) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("list") | None => {
            let sessions = store.list_root_sessions(200).map_err(|e| e.to_string())?;
            if json_mode {
                let summaries: Vec<Value> = sessions
                    .iter()
                    .map(|s| {
                        let (msgs, _) = crate::web_api::reconstruct_v2_messages(store, &s.id);
                        json!({
                            "id": s.id,
                            "title": s.title,
                            "updated_at": crate::web_api::ms_to_rfc3339(s.updated_at_ms),
                            "created_at": crate::web_api::ms_to_rfc3339(s.created_at_ms),
                            "message_count": msgs.len()
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({"sessions": summaries})).unwrap()
                );
            } else {
                println!("{}", serde_json::to_string_pretty(&sessions).unwrap());
            }
            Ok(0)
        }
        Some("show") => {
            let id = args.get(1).ok_or("usage: nola sessions show <id>")?;
            let session = store
                .get_session(id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("session '{id}' not found"))?;
            let events = store
                .read_event_range(id, 0, 5000)
                .map_err(|e| e.to_string())?;
            let (messages, _) = crate::web_api::reconstruct_v2_messages(store, id);
            let usage = crate::web_api::session_usage_json(store, id);
            let children: Vec<Value> = crate::web_server::build_conversation_task_projection_items(store, id)
                .into_iter().filter(|item| item["kind"] == "subagent").collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "session": session,
                    "child_sessions": children,
                    "message_count": messages.len(),
                    "event_count": events.len(),
                    "messages": messages,
                    "events": events,
                    "usage": usage
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("part") => {
            let id = args.get(1).ok_or("usage: nola sessions part <id> <seq>")?;
            let seq_raw = args.get(2).ok_or("usage: nola sessions part <id> <seq>")?;
            let seq: i64 = seq_raw
                .parse()
                .map_err(|_| format!("invalid event sequence '{seq_raw}' (expected integer)"))?;
            let events = store
                .read_event_range(id, seq, 1)
                .map_err(|e| e.to_string())?;
            let part = events
                .into_iter()
                .find(|ev| ev.seq == seq)
                .ok_or_else(|| format!("session '{id}' has no event at seq {seq}"))?;
            println!("{}", serde_json::to_string_pretty(&part).unwrap());
            Ok(0)
        }
        Some("sources") => {
            let id = args.get(1).ok_or("usage: nola sessions sources <id>")?;
            let _session = store
                .get_session(id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("session '{id}' not found"))?;
            if let Some(action) = args.get(2) {
                let enabled = match action.as_str() {
                    "enable" => true,
                    "disable" => false,
                    _ => return Err("nola sessions sources <id> [enable|disable <source-id>]".into()),
                };
                let source = args.get(3).filter(|_| args.len() == 4)
                    .ok_or("nola sessions sources <id> [enable|disable <source-id>]")?;
                crate::set_conversation_source(store, suite, id, source, enabled).map_err(|(_, message)| message)?;
            }
            let knowledge = crate::web_api::load_conversation_knowledge(store, id);
            let usage = session_source_usage(store, id);
            let events = store.read_event_range(id, 0, 2000).unwrap_or_default();
            let referenced_tools: BTreeSet<String> = events
                .iter()
                .filter_map(|ev| {
                    ev.payload
                        .get("name")
                        .or_else(|| ev.payload.get("tool_name"))
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                })
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "session_id": id,
                    "knowledge": knowledge,
                    "data_source_usage": usage,
                    "referenced_tools": referenced_tools
                }))
                .unwrap()
            );
            Ok(0)
        }
        Some("delete") => {
            let id = args.get(1).ok_or("usage: nola sessions delete <id>")?;
            store.delete_session(id).map_err(|e| e.to_string())?;
            println!("{}", json!({"ok": true, "deleted": true, "id": id}));
            Ok(0)
        }
        Some("backup") => {
            let dest = args.get(1).ok_or("usage: nola sessions backup <dest.db>")?;
            store
                .backup_to(Path::new(dest))
                .map_err(|e| e.to_string())?;
            println!("{}", json!({"backup": dest}));
            Ok(0)
        }
        Some(other) => Err(format!(
            "unknown sessions subcommand '{other}' (expected list|show|part|sources|delete|backup)"
        )),
    }
}

pub(super) fn handle_modules_cmd(suite: &ModulesSuite, args: &[String]) -> Result<u8, String> {
    let kind = args.first().map(String::as_str).unwrap_or("goal");
    if kind == "skills" {
        let skills = nola_modules::skills::discover_skills(
            &suite.workspace_root,
            suite.user_home.as_deref(),
        );
        println!("{}", serde_json::to_string_pretty(&skills).unwrap());
        return Ok(0);
    }
    let items: Vec<Value> = suite.list_records(kind).map_err(|e| e.to_string())?;
    println!("{}", serde_json::to_string_pretty(&items).unwrap());
    Ok(0)
}

pub(super) fn handle_goal_cmd(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    opts: &CliOptions,
    args: &[String],
) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("create") => {
            let mut id: Option<String> = None;
            let mut title_parts: Vec<String> = Vec::new();
            let mut objective: Option<String> = None;
            let mut criteria: Vec<String> = Vec::new();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--id" => {
                        i += 1;
                        id = Some(args.get(i).ok_or("--id requires a value")?.clone());
                    }
                    "--objective" => {
                        i += 1;
                        objective = Some(args.get(i).ok_or("--objective requires text")?.clone());
                    }
                    "--criteria" => {
                        i += 1;
                        criteria.push(args.get(i).ok_or("--criteria requires text")?.clone());
                    }
                    other if other.starts_with('-') => {
                        return Err(format!("unknown goal create option '{other}'"));
                    }
                    other => title_parts.push(other.to_string()),
                }
                i += 1;
            }
            let title = title_parts.join(" ").trim().to_string();
            if title.is_empty() {
                return Err(
                    "usage: nola goal create <title> [--objective <text>] [--id <id>] [--criteria <text>]"
                        .into(),
                );
            }
            let ts = now_ms();
            let rec = ExtendedGoalRecord {
                id: id.unwrap_or_else(new_id),
                title: title.clone(),
                objective: objective.unwrap_or(title),
                workspace_root: suite.workspace_root.display().to_string(),
                status: GoalStatus::Pending,
                progress_notes: Vec::new(),
                created_at_ms: ts,
                updated_at_ms: ts,
                lease_until_ms: None,
                retry_count: 0,
                next_retry_at_ms: None,
                needs_user_question: None,
                acceptance_criteria: criteria,
                accepted: false,
            };
            suite
                .upsert_record("goal", &rec.id, &rec)
                .map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&rec).unwrap());
            Ok(0)
        }
        Some("pause") => {
            let goal_id = args
                .get(1)
                .ok_or("usage: nola goal pause <goal_id> [--note <text>]")?;
            let mut note: Option<String> = None;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--note" {
                    i += 1;
                    note = Some(args.get(i).ok_or("--note requires text")?.clone());
                }
                i += 1;
            }
            let mut rec = suite
                .get_record::<ExtendedGoalRecord>("goal", goal_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("goal '{goal_id}' not found"))?;
            rec.status = GoalStatus::Paused;
            rec.lease_until_ms = None;
            if let Some(n) = note {
                rec.progress_notes.push(format!("[paused] {n}"));
            }
            rec.updated_at_ms = now_ms();
            suite
                .upsert_record("goal", &rec.id, &rec)
                .map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&rec).unwrap());
            Ok(0)
        }
        Some("cancel") => {
            let goal_id = args
                .get(1)
                .ok_or("usage: nola goal cancel <goal_id> [--note <text>]")?;
            let mut note: Option<String> = None;
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--note" {
                    i += 1;
                    note = Some(args.get(i).ok_or("--note requires text")?.clone());
                }
                i += 1;
            }
            let mut rec = suite
                .get_record::<ExtendedGoalRecord>("goal", goal_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("goal '{goal_id}' not found"))?;
            rec.status = GoalStatus::Failed;
            rec.lease_until_ms = None;
            rec.next_retry_at_ms = None;
            rec.needs_user_question = None;
            rec.progress_notes.push(match note {
                Some(n) => format!("[cancelled] {n}"),
                None => "[cancelled] Cancelled by user".to_string(),
            });
            rec.updated_at_ms = now_ms();
            suite
                .upsert_record("goal", &rec.id, &rec)
                .map_err(|e| e.to_string())?;
            println!("{}", serde_json::to_string_pretty(&rec).unwrap());
            Ok(0)
        }
        Some("status") => {
            let goal_id = args.get(1).ok_or("usage: nola goal status <goal_id>")?;
            let rec = suite
                .get_record::<ExtendedGoalRecord>("goal", goal_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("goal '{goal_id}' not found"))?;
            println!("{}", serde_json::to_string_pretty(&rec).unwrap());
            Ok(0)
        }
        Some("run") => {
            let goal_id = args.get(1).ok_or("usage: nola goal run <goal_id>")?;
            let cfg = load_active_config(store);
            let mut route = resolve_model_route(&cfg)?;
            if let Some(ref m) = opts.model {
                route.model = m.clone();
            }
            if let Some(ref ep) = opts.endpoint {
                route.endpoint = ep.clone();
            }
            let caller: Arc<dyn ModelCaller> =
                Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
            let profile = resolve_profile(opts);
            let network_allowed = resolve_network_allowed(opts, &cfg);
            let policy = EffectivePolicy::load(
                &suite.workspace_root,
                suite.user_home.as_deref(),
                profile == PermissionProfile::AllowAll,
                Some(profile),
                network_allowed,
            );
            let done = GoalWorker::execute_goal(
                suite,
                caller,
                route,
                policy,
                goal_id,
                opts.max_steps.unwrap_or(32),
                Arc::new(AtomicBool::new(false)),
            )?;
            println!("{}", serde_json::to_string_pretty(&done).unwrap());
            Ok(0)
        }
        Some("list") | None => handle_modules_cmd(suite, &["goal".to_string()]),
        Some(other) => Err(format!(
            "unknown goal subcommand '{other}' (expected list|create|status|run|pause|cancel)"
        )),
    }
}

pub(super) fn handle_room_cmd(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    opts: &CliOptions,
    args: &[String],
) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("send") => {
            let room_id = args
                .get(1)
                .ok_or("usage: nola room send <room_id> <message> [--to <participant_id>]")?;
            let mut target_recipient: Option<String> = None;
            let mut msg_parts: Vec<&str> = Vec::new();
            let mut i = 2;
            while i < args.len() {
                if args[i] == "--to" {
                    i += 1;
                    let rec = args
                        .get(i)
                        .ok_or("--to requires a participant id or name")?;
                    target_recipient = Some(rec.clone());
                } else {
                    msg_parts.push(args[i].as_str());
                }
                i += 1;
            }
            let msg = msg_parts.join(" ");
            if msg.trim().is_empty() {
                return Err("room message cannot be empty".into());
            }
            let cfg = load_active_config(store);
            let mut route = resolve_model_route(&cfg)?;
            if let Some(ref m) = opts.model {
                route.model = m.clone();
            }
            if let Some(ref ep) = opts.endpoint {
                route.endpoint = ep.clone();
            }
            let caller: Arc<dyn ModelCaller> =
                Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
            let profile = resolve_profile(opts);
            let network_allowed = resolve_network_allowed(opts, &cfg);
            let policy = EffectivePolicy::load(
                &suite.workspace_root,
                suite.user_home.as_deref(),
                profile == PermissionProfile::AllowAll,
                Some(profile),
                network_allowed,
            );
            let replies = RoomRuntime::send_message_to(
                suite,
                caller,
                route,
                policy,
                room_id,
                &msg,
                target_recipient.as_deref(),
            )?;
            println!("{}", serde_json::to_string_pretty(&replies).unwrap());
            Ok(0)
        }
        Some("list") | None => handle_modules_cmd(suite, &["agent_room".to_string()]),
        Some(other) => Err(format!("unknown room subcommand '{other}'")),
    }
}

pub(super) fn handle_scheduler_cmd(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    opts: &CliOptions,
    args: &[String],
) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("tick") => {
            let cfg = load_active_config(store);
            let mut route = resolve_model_route(&cfg)?;
            if let Some(ref m) = opts.model {
                route.model = m.clone();
            }
            if let Some(ref ep) = opts.endpoint {
                route.endpoint = ep.clone();
            }
            let caller: Arc<dyn ModelCaller> =
                Arc::new(crate::config::http_model_caller(300).map_err(|e| e.to_string())?);
            let profile = resolve_profile(opts);
            let network_allowed = resolve_network_allowed(opts, &cfg);
            let policy = EffectivePolicy::load(
                &suite.workspace_root,
                suite.user_home.as_deref(),
                profile == PermissionProfile::AllowAll,
                Some(profile),
                network_allowed,
            );
            let results = AutomationScheduler::run_due(suite, caller, route, policy, Utc::now());
            let mut any_failed = false;
            let items: Vec<Value> = results
                .into_iter()
                .map(|(id, r)| match r {
                    Ok(out) => json!({"id": id, "ok": true, "output": out, "error": Value::Null}),
                    Err(err) => {
                        any_failed = true;
                        json!({"id": id, "ok": false, "output": Value::Null, "error": err})
                    }
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&items).unwrap());
            Ok(if any_failed { 1 } else { 0 })
        }
        Some("list") | None => handle_modules_cmd(suite, &["automation".to_string()]),
        Some(other) => Err(format!("unknown scheduler subcommand '{other}'")),
    }
}

pub(super) fn handle_update_cmd(args: &[String]) -> Result<u8, String> {
    match args.first().map(String::as_str) {
        Some("check") | None => {
            let url = args.get(1).map(String::as_str).unwrap_or("");
            let res = check_for_update(url, env!("CARGO_PKG_VERSION"))?;
            println!("{}", serde_json::to_string_pretty(&res).unwrap());
            Ok(0)
        }
        Some("verify-feed") => {
            let mut source_path: Option<PathBuf> = None;
            let mut feed_path: Option<PathBuf> = None;
            let mut target_filter: Option<String> = None;
            let mut positional: Vec<String> = Vec::new();
            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--source" => {
                        i += 1;
                        source_path = Some(PathBuf::from(
                            args.get(i).ok_or("--source requires a file path")?,
                        ));
                    }
                    "--feed" => {
                        i += 1;
                        feed_path = Some(PathBuf::from(
                            args.get(i).ok_or("--feed requires a file path")?,
                        ));
                    }
                    "--target" => {
                        i += 1;
                        target_filter = Some(
                            args.get(i)
                                .ok_or("--target requires a target name")?
                                .clone(),
                        );
                    }
                    other if other.starts_with('-') => {
                        return Err(format!("unknown update verify-feed option '{other}'"));
                    }
                    other => positional.push(other.to_string()),
                }
                i += 1;
            }
            let src = source_path
                .or_else(|| positional.first().map(PathBuf::from))
                .ok_or(
                    "usage: nola update verify-feed --source <update-source.json> --feed <feed.json> [--target <target>]",
                )?;
            let feed = feed_path
                .or_else(|| positional.get(1).map(PathBuf::from))
                .ok_or(
                    "usage: nola update verify-feed --source <update-source.json> --feed <feed.json> [--target <target>]",
                )?;
            if target_filter.is_none() {
                target_filter = positional.get(2).cloned();
            }
            let source_bytes = fs::read(&src)
                .map_err(|e| format!("failed to read source '{}': {e}", src.display()))?;
            let feed_bytes = fs::read(&feed)
                .map_err(|e| format!("failed to read feed '{}': {e}", feed.display()))?;
            let verified = verify_signed_feed_bytes(&source_bytes, &feed_bytes)?;
            if let Some(ref target) = target_filter {
                let found = verified
                    .get("targets")
                    .and_then(|v| v.as_array())
                    .is_some_and(|arr| {
                        arr.iter().any(|t| {
                            t.get("target").and_then(|s| s.as_str()) == Some(target.as_str())
                        })
                    });
                if !found {
                    return Err(format!(
                        "signed feed verified, but does not contain target '{target}'"
                    ));
                }
            }
            println!("{}", serde_json::to_string_pretty(&verified).unwrap());
            Ok(0)
        }
        Some("download") => {
            if let [_, directory] = args {
                let directory = Path::new(directory);
                if !directory.is_absolute() {
                    return Err("usage: nola update download <absolute-directory>".into());
                }
                let update = check_for_update("", env!("CARGO_PKG_VERSION"))?;
                let artifact = update.latest.ok_or(update.status)?;
                if artifact.kind == "store" {
                    return Err(format!("Store: {}", artifact.download_url));
                }
                let receipt = nola_modules::updater::download_update_package_with_size(
                    &artifact.download_url, &artifact.sha256, artifact.size, directory,
                )?;
                println!("{}", serde_json::to_string_pretty(&receipt).unwrap());
                return Ok(0);
            }
            let url = args
                .get(1)
                .ok_or("usage: nola update download <https://...> <dest_dir> --sha256 <hex>")?;
            let dest_dir = args
                .get(2)
                .ok_or("usage: nola update download <https://...> <dest_dir> --sha256 <hex>")?;
            let mut sha256: Option<String> = None;
            let mut i = 3;
            while i < args.len() {
                if args[i] == "--sha256" {
                    i += 1;
                    sha256 = Some(
                        args.get(i)
                            .ok_or("--sha256 requires a 64-char hex digest")?
                            .clone(),
                    );
                } else {
                    return Err(format!("unknown update download option '{}'", args[i]));
                }
                i += 1;
            }
            let res = download_update_package(url, sha256.as_deref(), Path::new(dest_dir))?;
            println!("{}", serde_json::to_string_pretty(&res).unwrap());
            Ok(0)
        }
        Some(other) => Err(format!(
            "unknown update subcommand '{other}' (expected check|verify-feed|download)"
        )),
    }
}

pub(super) fn handle_wiki_cmd(
    store: &Store,
    default_workspace: &Path,
    opts: &CliOptions,
    args: &[String],
) -> Result<u8, String> {
    let target_ws = args
        .first()
        .filter(|s| !s.starts_with('-'))
        .map(PathBuf::from)
        .unwrap_or_else(|| default_workspace.to_path_buf());
    let arch = codebase_architecture(store, &target_ws, 50)?;
    let rendered = if opts.json_mode {
        serde_json::to_string_pretty(&arch).unwrap_or_else(|_| "{}".into())
    } else {
        let mut md = String::new();
        md.push_str(&format!(
            "# Codebase Architecture Wiki\n\n- **Workspace**: `{}`\n- **Indexed Files**: {}\n- **Symbols**: {}\n- **Edges**: {}\n\n## Modules\n\n| Module | Files | Symbols | Languages |\n| --- | ---: | ---: | --- |\n",
            arch["workspace_root"].as_str().unwrap_or(""),
            arch["total_files"].as_u64().unwrap_or(0),
            arch["total_symbols"].as_u64().unwrap_or(0),
            arch["total_edges"].as_u64().unwrap_or(0),
        ));
        if let Some(mods) = arch.get("modules").and_then(|v| v.as_array()) {
            for m in mods {
                let langs = m
                    .get("languages")
                    .and_then(|v| v.as_array())
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                md.push_str(&format!(
                    "| `{}` | {} | {} | {} |\n",
                    m["module"].as_str().unwrap_or("."),
                    m["file_count"].as_u64().unwrap_or(0),
                    m["symbol_count"].as_u64().unwrap_or(0),
                    langs
                ));
            }
        }
        if let Some(deps) = arch
            .get("cross_file_dependencies")
            .and_then(|v| v.as_array())
        {
            if !deps.is_empty() {
                md.push_str("\n## Cross-File Dependencies\n\n");
                for dep in deps.iter().take(25) {
                    md.push_str(&format!(
                        "- `{}` -> `{}` ({} refs)\n",
                        dep["from_file"].as_str().unwrap_or(""),
                        dep["to_file"].as_str().unwrap_or(""),
                        dep["reference_count"].as_u64().unwrap_or(0),
                    ));
                }
            }
        }
        md
    };
    if let Some(ref out_path) = opts.output_file {
        reject_if_symlink(out_path)?;
        if let Some(parent) = out_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
        }
        fs::write(out_path, &rendered)
            .map_err(|e| format!("failed to write wiki output '{}': {e}", out_path.display()))?;
    }
    println!("{rendered}");
    Ok(0)
}
