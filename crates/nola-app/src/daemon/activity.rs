// SPDX-License-Identifier: AGPL-3.0-only
//! Shared activity projection for native, daemon and HTTP clients.
use super::*;

type Failure = (&'static str, String);

fn collect(store: &Store, suite: &ModulesSuite, args: &Value, detail: Option<&str>) -> Result<Vec<Value>, Failure> {
    let input = args.get("input").unwrap_or(args);
    // The history of one task holds only its runs.
    let task_filter = pick_str(&[input, args], &["automation_id"]).filter(|id| !id.is_empty());
    let source_filter = task_filter.map(|_| "automation").or_else(|| pick_str(&[input, args], &["source"]))
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let section_filter = pick_str(&[input, args], &["section"])
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));
    let needs_response_filter = pick_bool(&[input, args], &["needs_response"]);
    let query_filter = pick_str(&[input, args], &["query"])
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let clean_summary = |raw: &str, max_chars: usize| -> String {
        nola_types::strip_markdown_preview(raw, max_chars.min(180))
    };
    let matches_query = |title: &str, summary: &str, extra: &str| -> bool {
        match query_filter {
            None => true,
            Some(ref q) => {
                title.to_lowercase().contains(q)
                    || summary.to_lowercase().contains(q)
                    || extra.to_lowercase().contains(q)
            }
        }
    };
    let include_interactions = source_filter.is_none_or(|src| {
        src.eq_ignore_ascii_case("conversation")
            || src.eq_ignore_ascii_case("attention")
            || src.eq_ignore_ascii_case("interaction")
    });
    let include_explicit_conversations =
        source_filter.is_some_and(|src| src.eq_ignore_ascii_case("conversation"));
    let include_background_tasks = source_filter.is_none_or(|src| {
        src.eq_ignore_ascii_case("agent") || src.eq_ignore_ascii_case("background")
    });
    let include_automation = source_filter.is_none_or(|src| {
        src.eq_ignore_ascii_case("automation") || src.eq_ignore_ascii_case("background")
    });
    let include_goals = source_filter.is_none_or(|src| {
        src.eq_ignore_ascii_case("goal") || src.eq_ignore_ascii_case("background")
    });
    // Clients show the label, ask what `confirm` holds and send `command` as it is.
    let locale = crate::continuity::locale(pick_str(&[input, args], &["locale"]));
    let open_conversation = |style: &str, id: &str| {
        let mut action = crate::orchestrator::view::action("open", locale);
        action["id"] = json!("open_conversation");
        action["style"] = json!(style);
        action["target_id"] = json!(id);
        action
    };
    let mark_read = |id: &str| {
        let mut action = crate::orchestrator::view::action("read", locale);
        action["id"] = json!("mark_read");
        action["style"] = json!("secondary");
        action["target_id"] = json!(id);
        action["command"] = json!({"type": "notifications_mark_read", "id": id});
        action
    };
    let mut entries: Vec<Value> = Vec::new();
    let mut live_interaction_conv_ids = std::collections::HashSet::<String>::new();
    let make_entry = |id: &str,
                      run_id: &str,
                      conv_id: &str,
                      assistant_msg_id: &str,
                      source: &str,
                      kind: &str,
                      section: &str,
                      action_kind: &str,
                      title: &str,
                      summary: &str,
                      status: &str,
                      needs_resp: bool,
                      is_current: bool,
                      msg_count: usize,
                      ev_count: usize,
                      created_ms: i64,
                      updated_ms: i64| {
        json!({
            "id": id,
            "activity_id": id,
            "run_id": run_id,
            "conversation_id": conv_id,
            "assistant_message_id": assistant_msg_id,
            "source": source,
            "kind": kind,
            "section": section,
            "action_kind": action_kind,
            "title": title,
            "summary": summary,
            "status": status,
            "needs_response": needs_resp,
            "is_current": is_current,
            "message_count": msg_count,
            "event_count": ev_count,
            "created_at": crate::web_api::ms_to_rfc3339(created_ms),
            "updated_at": crate::web_api::ms_to_rfc3339(updated_ms),
            "created_at_ms": created_ms,
            "completed_at_ms": (section == "outcome" || status == "failed").then_some(updated_ms),
            "updated_at_ms": updated_ms
        })
    };
    // 1. Live InteractionHub pending approvals, questions & device tools (authoritative FIFO).
    if include_interactions {
        let rt = crate::shared_conversation_runtime();
        for pending in rt.interactions().all_pending() {
            let conv_id = pending.conversation_id().to_string();
            let conv_title = store.get_session(&conv_id).storage_err()?.map(|s|s.title).unwrap_or_else(||conv_id.clone());
            let created_ms = pending.created_at_ms();
            let req_id = pending.request_id().to_string();
            let run_id = format!("interaction-{req_id}");
            live_interaction_conv_ids.insert(conv_id.clone());
            let (title, summary, kind, section, action_kind, status, needs_resp) =
                match &pending {
                    nola_engine::PendingInteractionView::Approval {
                        tool_name,
                        target_key,
                        reason,
                        target_preview,
                        ..
                    } => {
                        let title = crate::approval_words::heading(locale.tool_label(tool_name), locale);
                        let about = target_preview.as_deref().filter(|text| !text.trim().is_empty()).map(str::to_owned)
                            .or_else(|| crate::approval_words::explanation(reason, locale))
                            .or_else(|| (target_key != tool_name).then(|| target_key.clone()));
                        // A list names what it is about in its first line. That is often the title of the chat.
                        let about = about.as_deref().and_then(|text| text.lines().map(str::trim).find(|line| !line.is_empty()))
                            .map(|line| clean_summary(line, 120)).filter(|line| *line != conv_title);
                        let detail = about.map_or_else(|| conv_title.clone(), |about| format!("{about} · {conv_title}"));
                        (
                            title,
                            detail,
                            "approval",
                            "attention",
                            "approve",
                            "waiting",
                            true,
                        )
                    }
                    nola_engine::PendingInteractionView::UserQuestion {
                        question,
                        options,
                        ..
                    } => {
                        let detail = if options.is_empty() {
                            conv_title.clone()
                        } else {
                            format!("{} · {}", options.join(" / "), conv_title)
                        };
                        (
                            clean_summary(question, 100),
                            clean_summary(&detail, 160),
                            "question",
                            "attention",
                            "reply",
                            "waiting",
                            true,
                        )
                    }
                    nola_engine::PendingInteractionView::DeviceTool {
                        tool_name,
                        capability,
                        ..
                    } => (
                        format!("{tool_name} ({capability})"),
                        conv_title.clone(),
                        "device_tool",
                        "running",
                        "inspect",
                        "running",
                        false,
                    ),
                };
            if !matches_query(&title, &summary, &conv_title) {
                continue;
            }
            let mut item = make_entry(
                &format!("interaction:{req_id}"), &run_id, &conv_id, "",
                "conversation", kind, section, action_kind, &title, &summary,
                status, needs_resp, false, 0, 0, created_ms, created_ms,
            );
            item["interaction_request_id"] = json!(req_id);
            entries.push(item);
        }
    }
    // The inbox needs only sessions with pending waits or an active turn.
    // Do not read the transcript of every idle session on each refresh.
    if include_interactions && detail.is_none() {
        let rt = crate::shared_conversation_runtime();
        let waits: std::collections::HashSet<_> = store.list_kv_prefix("open_waits:").storage_err()?
            .into_iter().filter(|(_,v)| v.as_array().is_some_and(|a| !a.is_empty()))
            .filter_map(|(k,_)| k.strip_prefix("open_waits:").map(str::to_owned)).collect();
        let sessions = if include_explicit_conversations {
            store.list_sessions(200).storage_err()?
        } else {
            let mut ids = waits.clone();
            ids.extend(rt.active_conversation_ids());
            ids.into_iter().map(|id| store.get_session(&id)).collect::<Result<Vec<_>,_>>().storage_err()?.into_iter().flatten().collect()
        };
        for s in sessions {
            if live_interaction_conv_ids.contains(&s.id) { continue; }
            let open_waits = waits.contains(&s.id);
            if rt.is_conversation_active(&s.id) && !open_waits {
                let text = rt.snapshot(&s.id).live_turn.map(|turn| turn.text).unwrap_or_default();
                let summary = clean_summary(&text, 160);
                if matches_query(&s.title, &summary, &s.id) {
                    entries.push(make_entry(&s.id, &format!("run-{}",s.id), &s.id, "", "conversation", "conversation",
                        "running", "inspect", &s.title, &summary, "running", false, true, 0, 0, s.created_at_ms, s.updated_at_ms));
                }
                continue;
            }
            let (msgs, evs) = crate::web_api::reconstruct_v2_messages(store, &s.id);
            let last_assistant = msgs
                .iter()
                .rev()
                .find(|m| m.str_any(&["role"]) == Some("assistant"));
            let assistant_message_id = last_assistant
                .and_then(|m| m.str_any(&["id"]))
                .map(ToString::to_string)
                .unwrap_or_default();
            let last_summary = msgs
                .last()
                .and_then(|m| m.str_any(&["content"]))
                .map(|t| clean_summary(t, 160))
                .unwrap_or_default();
            let section = if open_waits { "attention" } else { "outcome" };
            let action_kind = if open_waits { "reply" } else { "open" };
            if !matches_query(&s.title, &last_summary, &s.id) {
                continue;
            }
            entries.push(make_entry(
                &s.id, &format!("run-{}", s.id), &s.id, &assistant_message_id,
                "conversation", if open_waits { "question" } else { "conversation" },
                section, action_kind, &s.title, &last_summary,
                if open_waits { "waiting" } else { "completed" },
                open_waits, open_waits, msgs.len(), evs.len(),
                s.created_at_ms, s.updated_at_ms,
            ));
        }
    }
    // 3. Durable background subagent tasks (`durable_task`).
    if include_background_tasks {
        let tasks = store.list_module_records::<Value>("durable_task").storage_err()?;
        for t in tasks {
            let task_id = t.str_or(&["task_id", "id"], "")
                .to_string();
            if task_id.is_empty() {
                continue;
            }
            let conv_id = t.str_or(&["parent_session_id", "conversation_id", "session_id"], "")
                .to_string();
            let status_raw = t.str_or(&["status"], "completed")
                .to_ascii_lowercase();
            let (status, section, action_kind, needs_resp) = match status_raw.as_str() {
                "running" | "in_progress" | "queued" | "pending" => {
                    ("running", "running", "inspect", false)
                }
                "failed" | "error" | "interrupted" => {
                    ("failed", "attention", "retry", true)
                }
                "waiting" | "waiting_input" | "waiting_for_input" | "needs_response" | "needs_user" => {
                    ("waiting", "attention", "reply", true)
                }
                "stopped" | "cancelled" | "canceled" => {
                    ("cancelled", "outcome", "open", false)
                }
                _ => ("completed", "outcome", "open", false),
            };
            let title = t.str_any(&["title", "role", "agent_name", "prompt"])
                .map(|s| clean_summary(s, 80))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| task_id.clone());
            let summary_raw = t.str_or(&["summary", "result", "output", "error", "last_event_summary", "progress", "prompt"], "");
            let summary = clean_summary(summary_raw, 160);
            let progress_text = t.str_any(&["progress", "progress_text", "last_event_summary", "active_tool"])
                .map(|s| clean_summary(s, 80))
                .filter(|s| !s.is_empty());
            if !matches_query(&title, &summary, &conv_id) {
                continue;
            }
            let created_ms = t.i64_any(&["created_at_ms", "started_at_ms"])
                .unwrap_or_default();
            let updated_ms = t.i64_any(&["updated_at_ms", "ended_at_ms", "completed_at_ms"])
                .unwrap_or(created_ms);
            let mut item = make_entry(
                &task_id, &task_id, &conv_id, "", "agent", "background_task",
                section, action_kind, &title, &summary, status, needs_resp,
                false, 0, 0, created_ms, updated_ms,
            );
            item["progress_text"] = json!(progress_text);
            item["execution_backend"] = t
                .str_non_empty(&["execution_backend", "backend"])
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            item["resolved_model"] = t
                .str_non_empty(&["resolved_model", "model"])
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            item["reasoning_effort"] = t
                .str_non_empty(&["reasoning_effort"])
                .map(|s| json!(s))
                .unwrap_or(Value::Null);
            if detail == Some(task_id.as_str()) { item["result_text"] = json!(t.str_or(&["result","output","error","summary"],summary_raw)); }
            entries.push(item);
        }
    }
    // A run that needs the person is one row, not a run and a notice. It asks until its notice is read.
    let news = crate::notices::list(store, pick_str(&[input, args], &["locale"]), true, None, usize::MAX).storage_err()?.0;
    let mut told = std::collections::HashSet::new();
    if include_automation {
        let mut runs = std::collections::BTreeMap::new();
        for r in suite.list_records::<Value>("automation_run").storage_err()? {
            if let Some(id) = r.str_non_empty(&["id","run_id","occurrence_id"]) {
                runs.insert(id.to_owned(), (r, Value::Null));
            }
        }
        for result in suite.list_records::<Value>("automation_result").storage_err()? {
            if let Some(id) = result.str_non_empty(&["runId","resultId"]).map(str::to_owned) {
                runs.entry(id).or_default().1 = result;
            }
        }
        for (id, (run, result)) in runs {
            let auto_id = run.str_non_empty(&["automation_id","definition_id"]).or_else(||result.str_any(&["sourceId"])).unwrap_or("");
            if task_filter.is_some_and(|task| task != auto_id) { continue; }
            let owner = run.str_non_empty(&["conversation_id","session_id"]).or_else(||result.str_any(&["conversationId"])).unwrap_or("");
            let title = result.str_non_empty(&["sourceName"]).or_else(|| run.str_non_empty(&["title","name"]))
                .or_else(|| run["definition"].str_non_empty(&["name","title"])).unwrap_or(auto_id);
            let status = crate::automation_results::status(
                result.str_any(&["status"]).or_else(|| run.str_any(&["status"])).unwrap_or("completed"), result.str_any(&["failureCode"]));
            let went_wrong = crate::automation_results::went_wrong(status);
            // Nothing new is worth a line only in the history of automations.
            if status == "skipped" && source_filter.is_none() { continue; }
            let text = result.str_non_empty(&["llmSummaryText","previewText"])
                .or_else(|| run.str_any(&["summary","output","result","error"])).unwrap_or("");
            let text = if went_wrong { crate::reasons::explain(text, locale) } else { text.to_owned() };
            let summary = clean_summary(&text, 160);
            if !matches_query(title, &summary, auto_id) { continue; }
            let notice = news.iter().find(|n| n.run_id.as_deref() == Some(id.as_str()) && n.opens == nola_modules::NotificationPage::Conversation
                && matches!(n.kind, nola_modules::NotificationKind::AutomationFailed | nola_modules::NotificationKind::AutomationCompleted));
            told.extend(notice.map(|n| n.id.clone()));
            let needs = went_wrong && notice.is_some();
            let (section, action) = match status {
                "running" | "queued" => ("running", "inspect"),
                _ if needs => ("attention", "open"),
                _ => ("outcome", "open"),
            };
            let finished = result["createdAt"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.timestamp_millis());
            let updated = run.i64_any(&["updated_at_ms","finished_at_ms","completed_at_ms"]).filter(|ms| *ms > 0).or(finished);
            let created = run.i64_any(&["created_at_ms","started_at_ms","scheduled_for_ms"])
                .filter(|ms| *ms > 0).or(finished).or(updated).unwrap_or_default();
            let updated = updated.unwrap_or(created);
            let mut item = make_entry(&id, &id, owner, run.str_or(&["assistant_message_id"], ""), "automation", "automation",
                section, action, title, &summary, status, needs,
                section == "running", 0, 0, created, updated);
            item["automation_id"] = json!(auto_id);
            if let Some(notice) = notice {
                item["notification_id"] = json!(notice.id);
                let mut actions = vec![mark_read(&notice.id)];
                if !owner.is_empty() { actions.insert(0, open_conversation("primary", owner)); }
                item["actions"] = json!(actions);
            }
            if detail == Some(id.as_str()) { item["result_text"] = json!(text); }
            entries.push(item);
        }
    }
    // 5. Long-running goals (`goal`).
    if include_goals {
        use nola_types::GoalStatus;
        for goal in suite.list_records::<nola_modules::ExtendedGoalRecord>("goal").storage_err()? {
            let run = format!("goal-{}", goal.id);
            if detail.is_some_and(|id| id != run) {
                continue;
            }
            let question = goal.needs_user_question.as_deref()
                .filter(|q| goal.is_needs_user() && !q.trim().is_empty());
            let (status, section, action, needs_response) = match goal.status {
                GoalStatus::Pending | GoalStatus::Running => ("running", "running", "inspect", false),
                GoalStatus::Paused if question.is_some() => ("waiting", "attention", "reply", true),
                GoalStatus::Paused => ("paused", "outcome", "open", false),
                GoalStatus::Failed => ("failed", "attention", "retry", true),
                GoalStatus::Completed => ("completed", "outcome", "open", false),
            };
            let text = question.or_else(|| goal.progress_notes.iter().rev().find_map(|note| {
                let body = note.strip_prefix("[steps=").and_then(|s| s.split_once("] "))
                    .map_or(note.as_str(), |(_, body)| body).trim();
                (!body.is_empty()).then_some(body)
            })).unwrap_or(&goal.objective);
            let title = clean_summary(if goal.title.is_empty() { &goal.id } else { &goal.title }, 80);
            if !matches_query(&title, text, &goal.id) {
                continue;
            }
            let mut item = make_entry(
                &format!("goal:{}", goal.id), &run, "", "", "goal", "goal", section, action,
                &title, &clean_summary(text, 160), status, needs_response, false, 0, 0,
                goal.created_at_ms, goal.updated_at_ms,
            );
            if detail.is_some() {
                item["result_text"] = json!(text);
                item["source_conversation_id"] = json!(goal.worker_session_id());
            }
            entries.push(item);
        }
    }
    // 6. Multi-agent orchestration work items (ready_to_merge / running / failed) with inline actions.
    let include_orchestration = source_filter.is_none_or(|src| {
        src.eq_ignore_ascii_case("agent")
            || src.eq_ignore_ascii_case("background")
            || src.eq_ignore_ascii_case("orchestration")
    });
    if include_orchestration {
        let runs = crate::orchestrator::ExternalAgentOrchestrator::global().list_runs(store, Default::default(), locale);
        for run in runs {
            let conv_id = run["run"].str_or(&["conversation_id"], "");
            let run_title = run["run"].str_or(&["title"], "Orchestration");
            for wi in run["work_items"].as_array().into_iter().flatten() {
                let wid = wi.str_or(&["id"], "");
                if wid.is_empty() {
                    continue;
                }
                let st = wi.str_or(&["status"], "").to_ascii_lowercase();
                let (status, section, action_kind, needs_resp, tier) = match st.as_str() {
                    "ready_to_merge" => ("waiting", "attention", "merge_branch", true, "actionable"),
                    "running" | "verifying" | "waiting_quota" => ("running", "running", "inspect", false, "digest"),
                    "failed" => ("failed", "attention", "retry", true, "actionable"),
                    _ => continue,
                };
                let mut actions: Vec<Value> = wi["view"]["actions"].as_array().into_iter().flatten().filter_map(|offered| {
                    let (id, style, command) = match offered["id"].as_str()? {
                        "merge" => ("merge_branch", "primary", "orchestration_merge"),
                        "discard" => ("discard_branch", "destructive", "orchestration_discard"),
                        _ => return None,
                    };
                    let mut action = offered.clone();
                    action["id"] = json!(id);
                    action["style"] = json!(style);
                    action["target_id"] = json!(wid);
                    action["command"] = json!({"type": command, "work_id": wid, "locale": locale.code()});
                    Some(action)
                }).collect();
                actions.push(open_conversation(if status == "failed" { "primary" } else { "secondary" }, conv_id));
                let wi_title = wi.str_or(&["title"], run_title);
                let backend = wi.str_or(&["backend"], "nola");
                let view = &wi["view"];
                let summary = match view["notice"]["text"].as_str().or(wi.str_non_empty(&["output_summary"]).filter(|_| status == "waiting")) {
                    Some(text) => clean_summary(text, 160),
                    None => [view["progress"].as_str(), view["files"].as_str()].into_iter().flatten().collect::<Vec<_>>().join(" · "),
                };
                if !matches_query(wi_title, &summary, wid) {
                    continue;
                }
                let updated_ms = wi.i64_any(&["updated_at_ms"]).unwrap_or_default();
                let mut item = make_entry(
                    &format!("orch:{wid}"),
                    &format!("orch-{wid}"),
                    conv_id,
                    "",
                    "agent",
                    "orchestration",
                    section,
                    action_kind,
                    wi_title,
                    &summary,
                    status,
                    needs_resp,
                    status == "running",
                    0,
                    0,
                    updated_ms,
                    updated_ms,
                );
                item["work_id"] = json!(wid);
                item["opens"] = json!("review");
                if detail == Some(format!("orch:{wid}").as_str()) {
                    let parts = [view["notice"]["text"].as_str(), wi.str_non_empty(&["output_summary"])];
                    item["result_text"] = json!(parts.into_iter().flatten().collect::<Vec<_>>().join("\n\n"));
                }
                item["backend"] = json!(backend);
                item["execution_backend"] = wi
                    .str_non_empty(&["execution_backend", "backend"])
                    .map(|s| json!(s))
                    .unwrap_or_else(|| json!(backend));
                item["resolved_model"] = wi
                    .str_non_empty(&["resolved_model", "model"])
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
                item["reasoning_effort"] = wi
                    .str_non_empty(&["reasoning_effort"])
                    .map(|s| json!(s))
                    .unwrap_or(Value::Null);
                item["tier"] = json!(tier);
                item["actions"] = json!(actions);
                entries.push(item);
            }
        }
    }
    // 7. Unread Core notifications (9-locale rendered, strict allowlist, no health/holiday spam).
    let include_notifications = source_filter.is_none_or(|src| {
        src.eq_ignore_ascii_case("notification")
            || src.eq_ignore_ascii_case("attention")
            || src.eq_ignore_ascii_case("background")
    });
    if include_notifications {
        for n in news {
            if told.contains(&n.id) { continue; }
            // What a chat of this process asks and the delegated work are listed themselves.
            let asks = matches!(n.kind, nola_modules::NotificationKind::ApprovalRequired | nola_modules::NotificationKind::QuestionPending);
            if asks && n.conversation_id.as_ref().is_some_and(|id| live_interaction_conv_ids.contains(id)) { continue; }
            if include_orchestration && n.tier == nola_modules::NotificationTier::Actionable && n.opens == nola_modules::NotificationPage::Review { continue; }
            let (section, status, needs_resp, tier_str) = match n.tier {
                nola_modules::NotificationTier::Critical => ("attention", "waiting", true, "critical"),
                nola_modules::NotificationTier::Actionable => ("attention", "waiting", true, "actionable"),
                nola_modules::NotificationTier::Digest => {
                    ("outcome", "completed", false, "digest")
                }
            };
            if !matches_query(&n.title, &n.body, &n.id) {
                continue;
            }
            let conv_id = n.conversation_id.as_deref().unwrap_or("");
            let mut actions = Vec::new();
            if !conv_id.is_empty() {
                actions.push(open_conversation("primary", conv_id));
            }
            actions.push(mark_read(&n.id));
            let mut item = make_entry(
                &format!("notif:{}", n.id),
                &format!("notif-{}", n.id),
                conv_id,
                "",
                "notification",
                "notification",
                section,
                if needs_resp { "reply" } else { "open" },
                &n.title,
                &n.body,
                status,
                needs_resp,
                false,
                0,
                0,
                n.created_at_ms,
                n.updated_at_ms,
            );
            item["notification_id"] = json!(n.id);
            item["opens"] = json!(n.opens);
            item["count"] = json!(n.count);
            item["tier"] = json!(tier_str);
            item["actions"] = Value::Array(actions);
            entries.push(item);
        }
    }
    for entry in &mut entries { entry["status_text"] = json!(locale.run_status(crate::automation_results::status(entry.str_or(&["status"], ""), None))); }
    entries.retain(|e| {
        (needs_response_filter != Some(true) || e["needs_response"] == true)
            && section_filter.is_none_or(|section| e["section"].as_str().is_some_and(|s| s.eq_ignore_ascii_case(section)))
    });
    Ok(entries)
}

// A cursor carries the complete ordering key, so removing the anchor between
// requests does not restart pagination. Clients round-trip the token unchanged.
fn key(entry: &Value) -> (u8, std::cmp::Reverse<i64>, &str) {
    let rank = match entry["section"].as_str() {
        Some("attention") => 0,
        Some("running") => 1,
        _ => 2,
    };
    (rank, std::cmp::Reverse(entry["updated_at_ms"].as_i64().unwrap_or_default()), entry.str_or(&["run_id"], ""))
}

pub(super) fn list(store: &Store, suite: &ModulesSuite, args: &Value) -> Result<Value, Failure> {
    let input = args.get("input").unwrap_or(args);
    let limit = pick_u64(&[input, args], &["limit"]).unwrap_or(40).clamp(1, 200) as usize;
    let mut rows = collect(store, suite, args, None)?;
    rows.sort_by(|a, b| key(a).cmp(&key(b)));
    if let Some(cursor) = input.get("cursor").filter(|c| !c.is_null()) {
        let err = || ("invalid_argument", "invalid_activity_cursor".to_owned());
        let ts = cursor["created_at_ms"].as_i64().ok_or_else(err)?;
        let (rank, run) = cursor["run_id"].as_str().and_then(|s| s.split_once(':')).ok_or_else(err)?;
        let rank = rank.parse::<u8>().ok().filter(|r| *r <= 2).ok_or_else(err)?;
        rows.retain(|row| key(row) > (rank, std::cmp::Reverse(ts), run));
    }
    let more = rows.len() > limit;
    rows.truncate(limit);
    let cursor = rows.last().filter(|_| more).map(|row| {
        let (rank, std::cmp::Reverse(ts), run) = key(row);
        json!({"created_at_ms":ts,"run_id":format!("{rank}:{run}")})
    });
    Ok(json!({"entries":rows,"next_cursor":cursor}))
}

pub(super) fn detail(store: &Store, suite: &ModulesSuite, args: &Value) -> Result<Value, Failure> {
    let input = args.get("input").unwrap_or(args);
    let run = input.str_or(&["run_id","runId","activity_id","id"], "");
    let conversation = input.str_any(&["conversation_id","conversationId"]);
    let assistant = input.str_any(&["assistant_message_id","assistantMessageId"]);
    let host = store.get_kv("host_id").storage_err()?.unwrap_or_else(|| json!("local-host"));
    let runtime = crate::shared_conversation_runtime();
    if let Some(id) = conversation.or_else(|| run.strip_prefix("run-")).or_else(|| input.str_any(&["id","activity_id"])) {
        if !id.is_empty() && (run.is_empty() || (conversation.is_none() && run == id) || run == format!("run-{id}")) {
            if let Some(sess) = store.get_session(id).storage_err()? {
                let (messages, _) = crate::web_api::reconstruct_v2_messages(store, id);
                let last = messages.iter().rev().find(|m| m["role"] == "assistant");
                let selected = match assistant.filter(|v| !v.is_empty()) {
                    Some(msg) => messages.iter().rev().find(|m| m["role"] == "assistant" && m["id"] == msg),
                    None => last,
                };
                if selected.is_none() && assistant.is_some_and(|v| !v.is_empty()) {
                    return Ok(Value::Null);
                }
                let live = assistant.is_none_or(str::is_empty) && runtime.is_conversation_active(id);
                let waiting = !runtime.interactions().pending_for_conversation(id).is_empty()
                    || store.get_kv(&format!("open_waits:{id}")).storage_err()?.is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty()));
                let current = assistant.is_none_or(str::is_empty) || selected == last;
                let text = if live {
                    runtime.snapshot(id).live_turn.map(|t| t.text)
                } else {
                    selected.and_then(|m| m["content"].as_str()).map(str::to_owned)
                };
                let status = if waiting && current {"waiting"} else if live {"running"} else {"completed"};
                let locale = crate::continuity::locale(input.str_any(&["locale"]));
                let entry = json!({
                    "id":id,"activity_id":id,"run_id":format!("run-{id}"),"conversation_id":id,
                    "assistant_message_id":assistant.or_else(|| selected?.get("id")?.as_str()).unwrap_or_default(),
                    "source":"conversation","title":sess.title,"created_at_ms":sess.created_at_ms,
                    "completed_at_ms":(!live).then_some(sess.updated_at_ms),
                    "status":status,"status_text":locale.run_status(status),
                    "needs_response":waiting && current,"is_current":current,
                    "section":if waiting && current {"attention"} else if live {"running"} else {"outcome"},
                });
                let result = json!({
                    "id":id,"entry":entry,"source_conversation_id":id,"review_in_source":waiting && current,
                    "result_text":text,"result_has_more":false,"execution_host_id":host,"context_scope":"conversation",
                    "explanation":selected.filter(|_| !live).and_then(|m| m.get("reasoning")),
                });
                return Ok(result);
            }
        }
    }
    if run.is_empty() { return Ok(Value::Null); }
    let query = json!({"locale":input["locale"]});
    let Some(mut entry) = collect(store, suite, &query, Some(run))?.into_iter().find(|e| {
        e["run_id"] == run && conversation.is_none_or(|id| e["conversation_id"] == id)
            && assistant.is_none_or(|id| e["assistant_message_id"] == id)
    }) else { return Ok(Value::Null) };
    // Who reads what came of a run needs no reminder of it.
    if let Some(notice) = entry["notification_id"].as_str().filter(|_| entry["source"] == "automation") {
        nola_modules::mark_notifications_read(store, Some(notice), None, false).storage_err()?;
    }
    let id = entry.str_or(&["source_conversation_id", "conversation_id"], "").to_owned();
    let source = if id.is_empty() { None } else { store.get_session(&id).storage_err()?.map(|s| s.id) };
    let result = entry.as_object_mut().and_then(|obj| obj.remove("result_text"))
        .unwrap_or_else(|| entry["summary"].clone());
    Ok(json!({
        "source_conversation_id":source, "review_in_source":entry["needs_response"],
        "result_text":result, "result_has_more":false, "execution_host_id":host,
        "context_scope":"task", "explanation":null, "entry":entry
    }))
}
