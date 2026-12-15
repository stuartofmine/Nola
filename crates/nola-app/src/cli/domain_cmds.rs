// SPDX-License-Identifier: Apache-2.0
//! Domain CLI subcommand handlers: MCP, skills, memory, goals, sessions, modules, rooms, scheduler, update, wiki.

use crate::json_args::JsonValueExt;
use super::*;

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
                .memory_snapshot()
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
                    draft.str_any(&["id"])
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
            let scope = draft.str_any(&["scope"])
                .map(ToString::to_string)
                .or_else(|| existing_parts.as_ref().map(|(s, _)| s.clone()))
                .unwrap_or_else(|| "global".to_string());
            let kind = draft.str_any(&["kind"])
                .map(ToString::to_string)
                .or_else(|| existing_parts.as_ref().map(|(_, k)| k.clone()))
                .unwrap_or_else(|| "other".to_string());
            let content = draft.str_any(&["content"])
                .map(ToString::to_string)
                .or_else(|| existing.as_ref().map(|m| m.content.clone()))
                .unwrap_or_default();
            let title = draft.str_any(&["summary", "title"])
                .map(ToString::to_string)
                .or_else(|| existing.as_ref().map(|m| m.title.clone()))
                .unwrap_or_else(|| kind.clone());
            let tags: Vec<String> = draft.arr_any(&["tags"])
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
            let mut supersedes: Vec<String> = meta.arr_any(&["supersedes"])
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            if let Some(draft_sup) = draft.arr_any(&["supersedes"]) {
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
            let revision = existing.as_ref().map(|m| m.updated_at_ms);
            if !crate::web_api::commit_memory(store, &item, revision, &scope, &kind, Some(&meta_val))
                .map_err(|e| e.to_string())?
            {
                return Err(crate::tui::memory_revision_changed(lang));
            }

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
                    ev.payload.str_any(&["name", "tool_name"])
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

/// Short-lived worker for the Mac scheduler. While a job is running we must
/// continue admitting other minutes, with the same in-flight guards and store.
#[cfg(target_os = "macos")]
fn run_mac_scheduler_worker(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    opts: &CliOptions,
) -> Result<u8, String> {
    use std::sync::atomic::{AtomicBool, Ordering};
    let cancel = Arc::new(AtomicBool::new(false));
    let _signal = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&cancel))
        .map_err(|error| error.to_string())?;
    let mut workers = Vec::<std::thread::JoinHandle<()>>::new();
    let mut last_minute = None;
    loop {
        let at = Utc::now();
        let minute = at.timestamp().div_euclid(60);
        if last_minute != Some(minute) && !cancel.load(Ordering::Relaxed) {
            last_minute = Some(minute);
            if AutomationScheduler::has_scheduled_work(suite, at) {
                let cfg = load_active_config(store);
                let model = resolve_route_with_overrides(&cfg, opts, None).ok().and_then(|route| {
                    let caller: Arc<dyn ModelCaller> =
                        Arc::new(crate::config::http_model_caller(300).ok()?);
                    Some((caller, route))
                });
                let policy = EffectivePolicy::load(
                    &suite.workspace_root,
                    suite.user_home.as_deref(),
                    false,
                    Some(PermissionProfile::Cautious),
                    resolve_network_allowed(opts, &cfg),
                );
                workers.extend(AutomationScheduler::spawn_due_with_optional_llm(
                    suite, model, policy, at, Arc::clone(&cancel),
                ));
            }
        }
        workers.retain(|job| !job.is_finished());
        if workers.is_empty() {
            return Ok(0);
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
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
            #[cfg(target_os = "macos")]
            if std::env::var("NOLA_MAC_SCHEDULER_OWNER").as_deref() == Ok("worker") {
                return run_mac_scheduler_worker(store, suite, opts);
            }
            let cfg = load_active_config(store);
            let route = resolve_route_with_overrides(&cfg, opts, None)?;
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
                let found = verified.arr_any(&["targets"])
                    .is_some_and(|arr| {
                        arr.iter().any(|t| {
                            t.str_any(&["target"]) == Some(target.as_str())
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

