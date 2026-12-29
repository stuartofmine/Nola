// SPDX-License-Identifier: AGPL-3.0-only
//! `nola agent` (aliases `nola room`, `nola orch`) CLI subcommand for Multi-Agent inspection & control.

use std::path::Path;
use std::sync::Arc;

use nola_modules::bots::list_bots;
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::now_ms;
use serde_json::json;

use super::output::{facts, for_programs, heading, localized, say, say_with, table, text};
use crate::orchestrator::{ExternalAgentOrchestrator, RunScope};
use crate::verify_runtime::list_nodes;

pub(super) fn handle_agent_cmd(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    workspace: &Path,
    cmd_alias: &str,
    args: &[String],
    json_mode: bool,
) -> Result<u8, String> {
    let default_sub = match cmd_alias {
        "room" => "rooms",
        "orch" => "orch",
        _ => "status",
    };
    let sub = args.first().map(String::as_str).filter(|word| *word != "list").unwrap_or(default_sub);
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let out_json = json_mode || rest.iter().any(|a| a == "--json");

    match sub {
        "help" | "--help" | "-h" => {
            print!("{}", super::help::command(cmd_alias, crate::tui::i18n::TuiLocale::detect()).unwrap_or_default());
            Ok(0)
        }
        "status" => {
            let bots = list_bots(store);
            let experts_val =
                crate::daemon::rooms::dispatch_agent_room_command(store, suite, &json!({ "action": "list_experts" }))
                    .map_err(|(_, m)| m)?;
            let rooms_val = crate::daemon::rooms::dispatch_agent_room_command(store, suite, &json!({ "action": "list" }))
                .map_err(|(_, m)| m)?;
            let orch = ExternalAgentOrchestrator::new();
            let orch_runs = orch.list_runs(store, Default::default(), crate::tui::i18n::TuiLocale::detect());
            let nodes = list_nodes(store);
            let now = now_ms();
            let online_nodes = nodes.iter().filter(|n| n.is_online(now)).count();
            let experts_count = experts_val["experts"].as_array().map_or(0, Vec::len);
            let rooms_count = rooms_val["rooms"].as_array().map_or(0, Vec::len);
            let summary = json!({
                "bots": bots.len(),
                "experts": experts_count,
                "rooms": rooms_count,
                "orchestration_runs": orch_runs.len(),
                "verify_nodes_total": nodes.len(),
                "verify_nodes_online": online_nodes,
            });
            if out_json {
                println!("{summary}");
            } else {
                heading("Bots, experts and rooms");
                facts(&[
                    ("Bots", bots.len().to_string()),
                    ("Experts", experts_count.to_string()),
                    ("Rooms", rooms_count.to_string()),
                    ("External agent runs", orch_runs.len().to_string()),
                    ("Test computers online", format!("{online_nodes}/{}", nodes.len())),
                ]);
            }
            Ok(0)
        }
        "bots" => {
            let bots = list_bots(store);
            if out_json {
                println!("{}", json!({ "bots": bots, "count": bots.len() }));
            } else if bots.is_empty() {
                println!("{}", say("No bots yet. Create one on the Bots page of the app."));
            } else {
                table(&["ID", "NAME", "BACKEND", "MOBILE"], &bots.iter().map(|b| vec![
                    b.id.clone(), b.name.clone(), b.execution_backend.clone().unwrap_or_else(|| "nola".into()),
                    say(if b.mobile_accessible { "yes" } else { "no" }).to_owned(),
                ]).collect::<Vec<_>>());
            }
            Ok(0)
        }
        "experts" => {
            let val = crate::daemon::rooms::dispatch_agent_room_command(store, suite, &json!({ "action": "list_experts" }))
                .map_err(|(_, m)| m)?;
            if out_json {
                println!("{val}");
            } else {
                let experts = val["experts"].as_array().cloned().unwrap_or_default();
                if experts.is_empty() {
                    println!("{}", say("No experts yet."));
                } else {
                    table(&["ID", "NAME", "BACKEND", "MODEL"], &experts.iter().map(|ex| vec![
                        text(&ex["id"], ""), localized(ex, "name"), text(&ex["execution_backend"], "nola"),
                        text(&ex["model_override"], say("as in the chat")),
                    ]).collect::<Vec<_>>());
                }
            }
            Ok(0)
        }
        "templates" => {
            let val =
                crate::daemon::rooms::dispatch_agent_room_command(store, suite, &json!({ "action": "list_role_templates" }))
                    .map_err(|(_, m)| m)?;
            if out_json {
                println!("{val}");
            } else {
                let list = val["role_templates"].as_array().cloned().unwrap_or_default();
                table(&["ID", "NAME", "BACKEND", "DESCRIPTION"], &list.iter().map(|tpl| vec![
                    text(&tpl["id"], ""), text(&tpl["name"], ""), text(&tpl["recommended_backend"], "nola"), text(&tpl["description"], ""),
                ]).collect::<Vec<_>>());
            }
            Ok(0)
        }
        "rooms" => {
            let val = crate::daemon::rooms::dispatch_agent_room_command(store, suite, &json!({ "action": "list" }))
                .map_err(|(_, m)| m)?;
            if out_json {
                println!("{val}");
            } else {
                let rooms = val["rooms"].as_array().cloned().unwrap_or_default();
                if rooms.is_empty() {
                    println!("{}", say("No rooms yet."));
                } else {
                    table(&["ID", "NAME", "EXPERTS"], &rooms.iter().map(|r| vec![
                        text(&r["id"], ""), text(&r["name"], ""), r["participant_expert_ids"].as_array().map_or(0, Vec::len).to_string(),
                    ]).collect::<Vec<_>>());
                }
            }
            Ok(0)
        }
        "room-show" | "show" => {
            let rid = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or("usage: nola room show <id> [--json]")?;
            let val = crate::daemon::rooms::dispatch_agent_room_command(
                store,
                suite,
                &json!({ "action": "read", "room_id": rid }),
            )
            .map_err(|(_, m)| m)?;
            if out_json {
                println!("{val}");
            } else if val.is_null() {
                return Err(format!("agent room '{rid}' not found"));
            } else {
                let rm = val.get("room").unwrap_or(&val);
                facts(&[("Room", text(&rm["id"], rid)), ("Name", text(&rm["name"], "")), ("Revision", val["revision"].to_string())]);
                if let Some(parts) = rm["participants"].as_array().filter(|parts| !parts.is_empty()) {
                    println!();
                    table(&["ID", "NAME", "ACTIVE"], &parts.iter().map(|p| vec![
                        text(&p["agent_id"], ""), text(&p["display_name"], ""), say(if p["active"] == true { "yes" } else { "no" }).to_owned(),
                    ]).collect::<Vec<_>>());
                }
            }
            Ok(0)
        }
        "room-create" | "create" => {
            let mut name = String::new();
            let mut experts: Vec<String> = Vec::new();
            let mut ws = workspace.display().to_string();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--name" | "-n" => {
                        i += 1;
                        name = rest.get(i).ok_or("missing value for --name")?.clone();
                    }
                    "--experts" | "-e" => {
                        i += 1;
                        let raw = rest.get(i).ok_or("missing value for --experts")?;
                        experts.extend(
                            raw.split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string),
                        );
                    }
                    "--workspace" | "-w" => {
                        i += 1;
                        ws = rest.get(i).ok_or("missing value for --workspace")?.clone();
                    }
                    "--json" => {}
                    other => return Err(format!("unknown flag '{other}'")),
                }
                i += 1;
            }
            if name.trim().is_empty() {
                return Err("usage: nola room create --name <name> [--experts <id1,id2>] [--workspace <path>]".into());
            }
            let val = crate::daemon::rooms::dispatch_agent_room_command(
                store,
                suite,
                &json!({
                    "action": "create_room",
                    "name": name,
                    "workspace_root": ws,
                    "participant_expert_ids": experts,
                }),
            )
            .map_err(|(_, m)| m)?;
            if out_json {
                println!("{val}");
            } else {
                let rm = val.get("room").unwrap_or(&val);
                println!("{}", say_with("Created the room “{name}” ({id}).", &[("{name}", &text(&rm["name"], &name)), ("{id}", &text(&rm["id"], ""))]));
            }
            Ok(0)
        }
        "orch" | "runs" => {
            let mut conv: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--conversation" | "-c" => {
                        i += 1;
                        conv = Some(
                            rest.get(i)
                                .ok_or("missing value for --conversation")?
                                .clone(),
                        );
                    }
                    "--json" => {}
                    other => return Err(format!("unknown flag '{other}'")),
                }
                i += 1;
            }
            // A run whose program was closed must not look like it is still working.
            crate::orchestrator::recover_interrupted_runs(store);
            let orch = ExternalAgentOrchestrator::new();
            let runs = orch.list_runs(store, RunScope { conversation: conv.as_deref(), workspace: None }, crate::tui::i18n::TuiLocale::detect());
            if out_json {
                println!("{}", json!({ "runs": runs, "count": runs.len() }));
            } else if runs.is_empty() {
                println!("{}", say("No runs of external agents yet."));
            } else {
                let mut rows = Vec::new();
                let state = |record: &serde_json::Value| text(if for_programs() { &record["status"] } else { &record["view"]["status"] }, "");
                for entry in &runs {
                    rows.push(vec![text(&entry["run"]["id"], ""), state(&entry["run"]), String::new(), text(&entry["run"]["title"], "")]);
                    for item in entry["work_items"].as_array().into_iter().flatten() {
                        rows.push(vec![format!("  {}", text(&item["id"], "")), state(item), text(&item["backend"], ""), text(&item["title"], "")]);
                    }
                }
                table(&["ID", "STATUS", "BACKEND", "NAME"], &rows);
            }
            Ok(0)
        }
        "orch-diff" | "diff" => {
            let work_id = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or("usage: nola orch diff <work_id> [--json]")?;
            let orch = ExternalAgentOrchestrator::new();
            let report = orch.inspect_work_diff(store, work_id)?;
            if out_json {
                println!("{}", serde_json::to_value(&report).unwrap_or_else(|_| json!({})));
            } else {
                facts(&[("Work", report.work_id.clone()), ("Branch", report.branch.clone().unwrap_or_else(|| "-".into()))]);
                if report.diff_stat.is_empty() && report.diff_patch.is_empty() { println!("{}", say("No changes.")); }
                for part in [&report.diff_stat, &report.diff_patch].into_iter().filter(|part| !part.is_empty()) {
                    println!("\n{}", crate::tui::strip_untrusted_terminal_escapes(part));
                }
            }
            Ok(0)
        }
        "merge" | "discard" => {
            let work_id = rest.iter().find(|a| !a.starts_with('-')).ok_or("usage: nola orch <merge | discard> <work_id> [--json]")?;
            let orch = ExternalAgentOrchestrator::global();
            let item = if sub == "merge" { orch.merge_work_branch(store, work_id)? } else { orch.discard_work_branch(store, work_id)? };
            if out_json {
                println!("{}", json!({"ok": true, "work_item": item}));
            } else {
                println!("{}", say_with(if sub == "merge" { "Merged {name} into the workspace." } else { "Discarded {name}." }, &[("{name}", &item.title)]));
            }
            Ok(0)
        }
        "continue" | "followup" => {
            let mut words = rest.iter().filter(|a| *a != "--json");
            let usage = "usage: nola orch continue <work_id> <instruction> [--json]";
            let work_id = words.next().ok_or(usage)?;
            let prompt = words.map(String::as_str).collect::<Vec<_>>().join(" ");
            if prompt.trim().is_empty() { return Err(usage.into()); }
            crate::orchestrator::recover_interrupted_runs(store);
            let orch = ExternalAgentOrchestrator::global();
            let run_id = orch.send_followup(store, work_id, &prompt)?.run_id;
            // Show its progress. Ctrl+C ends only this view, the agent goes on.
            let mut shown = String::new();
            let items = loop {
                let (_, items, running) = orch.await_run(store, &run_id, 1, None)?;
                if !out_json {
                    for item in items.iter().filter(|item| &item.id == work_id) {
                        let tool = item.state.active_tool.as_deref().map(|tool| format!(" · {tool}")).unwrap_or_default();
                        let line = format!("{}{tool}", crate::orchestrator::view::item_status(item.status, crate::tui::i18n::TuiLocale::detect()));
                        if line != shown { println!("{}", crate::tui::strip_untrusted_terminal_escapes(&line)); shown = line; }
                    }
                }
                if !running { break items; }
            };
            let item = items.iter().find(|item| &item.id == work_id).ok_or("the task was deleted")?;
            if out_json { println!("{}", json!({"ok": item.error.is_none(), "work_item": item})); }
            else if let Some(result) = item.error.as_ref().or(item.output_summary.as_ref()) { println!("\n{}", crate::tui::strip_untrusted_terminal_escapes(result)); }
            Ok(u8::from(item.error.is_some()))
        }
        // Started by Nola itself, never typed.
        "keep" => {
            let [run_id, token, ..] = rest else { return Err("usage: nola orch keep <run_id> <token>".into()) };
            crate::orchestrator::keeper::keep(store, run_id, token).map(|()| 0)
        }
        "orch-cancel" | "cancel" => {
            let run_id = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or("usage: nola orch cancel <run_id> [--json]")?;
            let orch = ExternalAgentOrchestrator::new();
            let val = orch.cancel_run(store, run_id)?;
            if out_json {
                println!("{val}");
            } else {
                println!("{}", say_with("Cancelled the run {id}.", &[("{id}", run_id)]));
            }
            Ok(0)
        }
        other => Err(format!(
            "unknown {cmd_alias} subcommand '{other}'. Run 'nola {cmd_alias} --help' for usage."
        )),
    }
}
