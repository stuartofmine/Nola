// SPDX-License-Identifier: AGPL-3.0-only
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
            let (records, _) = crate::memory_control::active_memories(store, "").map_err(|e| e.to_string())?;
            output::print_value(&json!({"records": records}));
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
                const MAX_STDIN_JSON_BYTES: u64 = 2 * 1024 * 1024;
                let mut raw = String::new();
                io::stdin()
                    .take(MAX_STDIN_JSON_BYTES + 1)
                    .read_to_string(&mut raw)
                    .map_err(|e| format!("failed to read memory JSON from stdin: {e}"))?;
                if raw.len() as u64 > MAX_STDIN_JSON_BYTES {
                    return Err(format!("memory JSON from stdin exceeds {} MiB limit", MAX_STDIN_JSON_BYTES / (1024 * 1024)));
                }
                if raw.trim().is_empty() {
                    return Err(usage.to_string());
                }
                serde_json::from_str(raw.trim()).map_err(|e| format!("invalid memory JSON: {e}"))?
            };
            let op = if is_revise { "update" } else { "create" };
            let (item, meta) = crate::memory_control::edit(store, op, &draft, &Value::Null, explicit_id.as_deref())
                .map_err(|(code, message)| match code {
                    "memory_not_found" => crate::tui::memory_not_found(&message, lang),
                    "memory_snapshot_conflict" => crate::tui::memory_revision_changed(lang),
                    _ => message,
                })?;
            let record = crate::memory_control::memory_record(&item, meta.as_ref());
            output::print_value(&json!({"record": record}));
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
    let payload = req.val_any(&["payload", "control", "goal_control"]).unwrap_or(req);
    if payload.str_non_empty(&["operationId", "operation_id"]).is_some() {
        let owner = req.str_non_empty(&["session_id", "conversation_id", "conversationId"])
            .ok_or("goal_ownership_mismatch")?;
        if !matches!(payload.str_non_empty(&["action"]), Some("pause" | "cancel" | "schedule")) {
            // A start or resume needs a new, identified model turn.
            return Err("invalid_goal_control".into());
        }
        let result = crate::conversation_goals::step_device(
            store, suite, owner, &json!({"control":payload}),
        ).map_err(|(_, message)| message)?;
        return Ok(json!({
            "type":"goal_control_result", "operation":"goal_control", "ok":true,
            "operationId":result["operation_id"], "session_id":owner, "result":result
        }));
    }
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
    // Legacy CLI controls may still address standalone goals. A scoped
    // goal must use the control token and its owning conversation.
    if store.with_read_snapshot(|view| view.goal_binding(goal_id)).map_err(|e| e.to_string())?.is_some() {
        return Err("goal_ownership_mismatch".into());
    }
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

fn resolve_session_id_prefix(store: &Store, raw_id: &str) -> Result<nola_types::Session, String> {
    let needle = raw_id.trim();
    if needle.is_empty() {
        return Err("session id must not be empty".into());
    }
    if let Some(exact) = store.get_session(needle).map_err(|e| e.to_string())? {
        return Ok(exact);
    }
    let matches: Vec<_> = store
        .list_sessions(500)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|s| s.id.starts_with(needle))
        .collect();
    match matches.len() {
        0 => Err(format!("session '{needle}' not found")),
        1 => Ok(matches.into_iter().next().unwrap()),
        n => Err(format!("ambiguous session id prefix '{needle}' ({n} matches); specify more characters")),
    }
}

pub(super) fn handle_sessions_cmd(store: &Store, suite: &ModulesSuite, args: &[String], json_mode: bool) -> Result<u8, String> {
    fn pad_display(text: &str, width: usize) -> String {
        let truncated = crate::tui::truncate_with_ellipsis(text, width);
        let w = crate::tui::str_display_width(&truncated);
        format!("{truncated}{}", " ".repeat(width.saturating_sub(w)))
    }

    match args.first().map(String::as_str).filter(|first| !first.starts_with('-')) {
        Some("list") | None => {
            let tail = if args.first().map(String::as_str) == Some("list") { &args[1..] } else { args };
            let mut limit: usize = 30;
            let mut search_query: Option<String> = None;
            let mut workspace_filter: Option<PathBuf> = None;
            let mut local_json = json_mode;
            let mut archived_only = false;
            let mut i = 0;
            while i < tail.len() {
                let raw = tail[i].as_str();
                let (flag, inline_val) = if let Some((f, v)) = raw.split_once('=') { (f, Some(v.to_string())) } else { (raw, None) };
                match flag {
                    "--json" => local_json = true,
                    "--archived" => archived_only = true,
                    "--all" | "-a" => limit = 200,
                    "--limit" | "-n" => {
                        let val = if let Some(v) = inline_val {
                            v
                        } else {
                            i += 1;
                            tail.get(i).cloned().ok_or("--limit requires a positive integer")?
                        };
                        let n: usize = val.parse().map_err(|_| format!("invalid --limit '{val}'"))?;
                        limit = n.clamp(1, 200);
                    }
                    "--search" | "-q" => {
                        let val = if let Some(v) = inline_val {
                            v
                        } else {
                            i += 1;
                            tail.get(i).cloned().ok_or("--search requires a query string")?
                        };
                        if !val.trim().is_empty() { search_query = Some(val.trim().to_ascii_lowercase()); }
                    }
                    "--workspace" | "-w" => {
                        let val = if let Some(v) = inline_val {
                            v
                        } else if let Some(next) = tail.get(i + 1).filter(|s| !s.starts_with('-')) {
                            i += 1;
                            next.clone()
                        } else {
                            ".".to_string()
                        };
                        let p = PathBuf::from(&val);
                        workspace_filter = Some(std::fs::canonicalize(&p).unwrap_or(p));
                    }
                    other if other.starts_with('-') => return Err(format!("unknown sessions list flag '{other}'")),
                    other => {
                        if let Ok(n) = other.parse::<usize>() {
                            limit = n.clamp(1, 200);
                        } else {
                            return Err(format!("unexpected sessions list argument '{other}'"));
                        }
                    }
                }
                i += 1;
            }

            let mut sessions = store.list_root_sessions(200).map_err(|e| e.to_string())?;
            if let Some(ref wf) = workspace_filter {
                sessions.retain(|s| {
                    let sp = std::fs::canonicalize(&s.workspace_root).unwrap_or_else(|_| PathBuf::from(&s.workspace_root));
                    sp == *wf || sp.starts_with(wf)
                });
            }
            if let Some(ref q) = search_query {
                sessions.retain(|s| {
                    s.id.to_ascii_lowercase().contains(q)
                        || s.title.to_ascii_lowercase().contains(q)
                        || s.workspace_root.to_ascii_lowercase().contains(q)
                        || s.model_id.as_deref().unwrap_or("").to_ascii_lowercase().contains(q)
                });
            }
            // A program gets every chat with its state. A person gets the list of the apps.
            if archived_only || !local_json { sessions.retain(|s| crate::web_api::session_is_archived(store, s) == archived_only); }
            let total_matched = sessions.len();
            let locale = TuiLocale::detect();
            sessions.truncate(limit);
            let live = crate::live_chats::list(store, &crate::shared_conversation_runtime(), locale);

            if local_json {
                let summaries: Vec<Value> = sessions
                    .iter()
                    .map(|s| {
                        let messages = crate::tui::session_message_count(store, &s.id);
                        json!({
                            "id": s.id,
                            "title": s.title,
                            "model_id": s.model_id,
                            "workspace_root": s.workspace_root,
                            "archived": crate::web_api::session_is_archived(store, s),
                            "live": live.get(&s.id),
                            "updated_at": crate::web_api::ms_to_rfc3339(s.updated_at_ms),
                            "created_at": crate::web_api::ms_to_rfc3339(s.created_at_ms),
                            "message_count": messages
                        })
                    })
                    .collect();
                output::print_value(&json!({"sessions": summaries}));
            } else if sessions.is_empty() {
                println!("{}", if search_query.is_some() || workspace_filter.is_some() {
                    locale.pick(["No sessions matched the filter.", "没有符合条件的会话。", "沒有符合條件的工作階段。", "条件に合う会話はありません。", "조건에 맞는 대화가 없습니다.",
                        "Keine passenden Chats.", "Ningún chat coincide.", "Aucune discussion ne correspond.", "Подходящих чатов нет.", "Nenhuma sessão correspondeu ao filtro.", "لم تتطابق أي جلسات مع عامل التصفية.", "Nessuna sessione corrisponde al filtro.", "फ़िल्टर से कोई सत्र मेल नहीं खाया।", "Tidak ada sesi yang cocok dengan filter."])
                } else {
                    locale.pick(["No sessions recorded yet.", "还没有会话。", "還沒有工作階段。", "会話はまだありません。", "아직 대화가 없습니다.",
                        "Noch keine Chats.", "Aún no hay chats.", "Aucune discussion pour l’instant.", "Чатов пока нет.", "Ainda não há sessões registradas.", "لا توجد جلسات مسجلة بعد.", "Ancora nessuna sessione registrata.", "अभी तक कोई सत्र रिकॉर्ड नहीं किया गया है।", "Belum ada sesi yang tercatat."])
                });
            } else {
                // A pipe keeps the English table that scripts already read.
                let tty = io::stdout().is_terminal();
                let locale = if tty { locale } else { TuiLocale::En };
                let dim = |text: String| if tty { format!("\x1b[2m{text}\x1b[0m") } else { text };
                let head: Vec<&str> = locale.pick([
                    "ID\tUPDATED\tMSGS\tMODEL\tWORKSPACE\tTITLE", "ID\t更新\t消息\t模型\t目录\t标题", "ID\t更新\t訊息\t模型\t目錄\t標題",
                    "ID\t更新\t件数\tモデル\tフォルダー\tタイトル", "ID\t수정\t메시지\t모델\t폴더\t제목", "ID\tGEÄNDERT\tNACHR.\tMODELL\tORDNER\tTITEL",
                    "ID\tCAMBIO\tMSJS\tMODELO\tCARPETA\tTÍTULO", "ID\tMODIFIÉ\tMSGS\tMODÈLE\tDOSSIER\tTITRE", "ID\tИЗМЕНЁН\tСООБЩ.\tМОДЕЛЬ\tПАПКА\tНАЗВАНИЕ", "ID\tATUALIZADA\tMSGS\tMODELO\tWORKSPACE\tTÍTULO", "ID\tمحدّث\tالرسائل\tالنموذج\tمساحة العمل\tالعنوان", "ID\tAGGIORNATA\tMSG\tMODELLO\tWORKSPACE\tTITOLO", "ID\tअपडेट किया गया\tसंदेश\tमॉडल\tवर्कस्पेस\tशीर्षक", "ID\tDIPERBARUI\tPESAN\tMODEL\tWORKSPACE\tJUDUL",
                ]).split('\t').collect();
                let count_width = crate::tui::str_display_width(head[2]).max(4);
                let count = |text: &str| format!("{}{text}", " ".repeat(count_width.saturating_sub(crate::tui::str_display_width(text))));
                let header = format!("{}  {}  {}  {}  {}  {}", pad_display(head[0], 10), pad_display(head[1], 12), count(head[2]),
                    pad_display(head[3], 22), pad_display(head[4], 16), head[5]);
                println!("{}", if tty { format!("\x1b[1m{header}\x1b[0m") } else { header });
                println!("{}", dim(if tty { "─" } else { "-" }.repeat(94)));
                for s in &sessions {
                    let messages = crate::tui::session_message_count(store, &s.id);
                    let short_id = pad_display(&s.id.chars().take(8).collect::<String>(), 10);
                    let ws = Path::new(&s.workspace_root).file_name().and_then(|n| n.to_str()).unwrap_or(&s.workspace_root);
                    let live = live.get(&s.id).filter(|_| tty)
                        .map(|chat| format!("  \x1b[38;5;{}m● {}\x1b[0m", if chat.waiting { 215 } else { 75 }, chat.text)).unwrap_or_default();
                    println!("{}  {}  {}  {}  {}{live}",
                        if tty { format!("\x1b[36m{short_id}\x1b[0m") } else { short_id },
                        dim(pad_display(&crate::tui::format_relative_time(s.updated_at_ms, now_ms(), locale), 12)),
                        count(&messages.to_string()),
                        dim(format!("{}  {}", pad_display(s.model_id.as_deref().unwrap_or("-"), 22), pad_display(ws, 16))),
                        s.title.replace('\n', " "));
                }
                if tty {
                    if total_matched > sessions.len() {
                        println!("{}", dim(format!("… {} / {total_matched} · nola sessions --all", sessions.len())));
                    }
                    println!("{}", dim("nola --session <id> · nola sessions show <id> · nola sessions -q <text>".into()));
                }
            }
            Ok(0)
        }
        Some("show") => {
            let raw_id = args.get(1).ok_or("usage: nola sessions show <id>")?;
            let session = resolve_session_id_prefix(store, raw_id)?;
            let id = session.id.as_str();
            let events = store
                .read_event_range(id, 0, 5000)
                .map_err(|e| e.to_string())?;
            let (messages, _) = crate::web_api::reconstruct_v2_messages(store, id);
            let usage = crate::web_api::session_usage_json(store, id);
            let children: Vec<Value> = crate::runtime_state::conversation_task_list(store, id, None).map_err(|e| e.to_string())?.tasks
                .into_iter().filter(|item| item["kind"] == "subagent").collect();
            output::print_value(&json!({
                    "session": session,
                    "child_sessions": children,
                    "message_count": messages.len(),
                    "event_count": events.len(),
                    "messages": messages,
                    "events": events,
                    "usage": usage
                }));
            Ok(0)
        }
        Some("part") => {
            let raw_id = args.get(1).ok_or("usage: nola sessions part <id> <seq>")?;
            let seq_raw = args.get(2).ok_or("usage: nola sessions part <id> <seq>")?;
            let session = resolve_session_id_prefix(store, raw_id)?;
            let id = session.id.as_str();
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
            output::print_value(&part);
            Ok(0)
        }
        Some("sources") => {
            let raw_id = args.get(1).ok_or("usage: nola sessions sources <id>")?;
            let session = resolve_session_id_prefix(store, raw_id)?;
            let id = session.id.as_str();
            if let Some(action) = args.get(2) {
                let enabled = match action.as_str() {
                    "enable" => true,
                    "disable" => false,
                    _ => return Err("nola sessions sources <id> [enable|disable <source-id>]".into()),
                };
                let source = args.get(3).filter(|_| args.len() == 4)
                    .ok_or("nola sessions sources <id> [enable|disable <source-id>]")?;
                crate::set_conversation_source(store, suite, id, source, enabled, crate::tui::i18n::TuiLocale::detect())
                    .map_err(|(_, message)| message)?;
            }
            let knowledge = crate::web_api::load_conversation_knowledge(store, id);
            let mut usage = list_data_source_usage(store).map_err(|e| e.to_string())?;
            usage.retain(|item| item["conversation_id"].as_str() == Some(id));
            let events = store.read_event_range(id, 0, 2000).unwrap_or_default();
            let referenced_tools: BTreeSet<String> = events
                .iter()
                .filter_map(|ev| {
                    ev.payload.str_any(&["name", "tool_name"])
                        .map(ToString::to_string)
                })
                .collect();
            output::print_value(&json!({
                    "session_id": id,
                    "knowledge": knowledge,
                    "data_sources": crate::web_api::conversation_source_items(store, id).map_err(|e| e.to_string())?,
                    "data_source_usage": usage,
                    "referenced_tools": referenced_tools
                }));
            Ok(0)
        }
        Some(action @ ("archive" | "unarchive" | "rename" | "fork")) => {
            let raw_id = args.get(1).ok_or_else(|| format!("usage: nola sessions {action} <id>"))?;
            let session = resolve_session_id_prefix(store, raw_id)?;
            project_cmd::change_session(store, suite, action, &session.id, &args[2..].join(" "))
        }
        Some("delete") => {
            let raw_id = args.get(1).ok_or("usage: nola sessions delete <id>")?;
            let session = resolve_session_id_prefix(store, raw_id)?;
            crate::continuity::authorize(store, &session.id).map_err(|(_, msg)| msg)?;
            let deleted = crate::runtime_state::delete_conversation_control_state(store, &crate::shared_conversation_runtime(), &session.id).map_err(|e| e.to_string())?;
            if deleted.is_empty() {
                return Err(format!("session '{}' not found", session.id));
            }
            println!("{}", json!({"ok": true, "deleted": true, "id": session.id, "deleted_ids": deleted}));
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
            "unknown sessions subcommand '{other}' (expected list|show|part|sources|rename|fork|archive|unarchive|delete|backup)"
        )),
    }
}

pub(super) fn handle_modules_cmd(suite: &ModulesSuite, args: &[String]) -> Result<u8, String> {
    let kind = args.first().map(String::as_str).unwrap_or("goal");
    if kind == "skills" {
        let skills = nola_modules::skills::discover_skills_detailed(
            &suite.store,
            &suite.workspace_root,
            suite.user_home.as_deref(),
        );
        output::print_value(&skills);
        return Ok(0);
    }
    let items: Vec<Value> = suite.list_records(kind).map_err(|e| e.to_string())?;
    output::print_value(&items);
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
                let model = resolve_route_with_overrides(&cfg, opts, None, None).ok().and_then(|route| {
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
        Some("tick" | "run") => {
            #[cfg(target_os = "macos")]
            if std::env::var("NOLA_MAC_SCHEDULER_OWNER").as_deref() == Ok("worker") {
                return run_mac_scheduler_worker(store, suite, opts);
            }
            let cfg = load_active_config(store);
            let route = resolve_route_with_overrides(&cfg, opts, None, None)?;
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
            output::print_value(&items);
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
            output::print_value(&res);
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
            let verified = crate::updater_control::verify_feed_files(
                &src,
                &feed,
                target_filter.as_deref(),
            )?;
            output::print_value(&verified);
            Ok(0)
        }
        Some("download") => {
            if let [_, directory] = args {
                let receipt = crate::updater_control::download_latest_to_dir(Path::new(directory))?;
                output::print_value(&receipt);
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
            output::print_value(&res);
            Ok(0)
        }
        Some(other) => Err(format!(
            "unknown update subcommand '{other}' (expected check|verify-feed|download)"
        )),
    }
}

