// SPDX-License-Identifier: AGPL-3.0-only
//! `nola agent` (aliases `nola room`, `nola orch`) CLI subcommand for Multi-Agent inspection & control.

use std::path::Path;
use std::sync::Arc;

use nola_modules::bots::list_bots;
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_types::now_ms;
use serde_json::json;

use crate::orchestrator::ExternalAgentOrchestrator;
use crate::verify_runtime::list_nodes;

const AGENT_USAGE: &str = "Usage:\n  \
    nola agent status [--json]\n  \
    nola agent bots [--json]\n  \
    nola agent experts [--json]\n  \
    nola agent templates [--json]\n  \
    nola agent rooms [--json]\n  \
    nola agent room-show <room_id> [--json]\n  \
    nola agent room-create --name <name> [--experts <id1,id2>] [--workspace <path>] [--json]\n  \
    nola agent orch [--conversation <id>] [--json]\n  \
    nola agent orch-diff <work_id> [--json]\n  \
    nola agent orch-cancel <run_id> [--json]";

pub(super) fn handle_agent_cmd(
    store: &Store,
    suite: &Arc<ModulesSuite>,
    workspace: &Path,
    cmd_alias: &str,
    args: &[String],
    json_mode: bool,
) -> Result<u8, String> {
    let default_sub = match cmd_alias {
        "room" | "rooms" => "rooms",
        "orch" => "orch",
        _ => "status",
    };
    let sub = args.first().map(String::as_str).unwrap_or(default_sub);
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let out_json = json_mode || rest.iter().any(|a| a == "--json");

    match sub {
        "help" | "--help" | "-h" => {
            println!("{AGENT_USAGE}");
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
            let orch_runs = orch.list_runs(store);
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
                println!("Multi-Agent & Cross-Network Overview");
                println!("  Bots                : {}", bots.len());
                println!("  Experts             : {experts_count}");
                println!("  Agent Rooms         : {rooms_count}");
                println!("  Orchestration Runs  : {}", orch_runs.len());
                println!("  Verify Nodes Online : {online_nodes}/{}", nodes.len());
            }
            Ok(0)
        }
        "bots" => {
            let bots = list_bots(store);
            if out_json {
                println!("{}", json!({ "bots": bots, "count": bots.len() }));
            } else if bots.is_empty() {
                println!("No Bots configured yet.");
            } else {
                println!("{:<24} {:<20} {:<10} {:<16}", "ID", "NAME", "MOBILE", "BACKEND");
                for b in &bots {
                    println!(
                        "{:<24} {:<20} {:<10} {:<16}",
                        b.id,
                        b.name,
                        if b.mobile_accessible { "yes" } else { "no" },
                        b.execution_backend.as_deref().unwrap_or("nola")
                    );
                }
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
                    println!("No Experts configured.");
                } else {
                    println!("{:<24} {:<22} {:<16} {:<18}", "ID", "NAME", "BACKEND", "MODEL");
                    for ex in &experts {
                        println!(
                            "{:<24} {:<22} {:<16} {:<18}",
                            ex["id"].as_str().unwrap_or(""),
                            ex["name"].as_str().unwrap_or(""),
                            ex["execution_backend"].as_str().unwrap_or("nola"),
                            ex["model_override"].as_str().unwrap_or("inherit")
                        );
                    }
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
                for tpl in &list {
                    println!(
                        "- {} ({}) [backend={}] — {}",
                        tpl["id"].as_str().unwrap_or(""),
                        tpl["name"].as_str().unwrap_or(""),
                        tpl["recommended_backend"].as_str().unwrap_or("nola"),
                        tpl["description"].as_str().unwrap_or("")
                    );
                }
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
                    println!("No Agent Rooms found.");
                } else {
                    println!("{:<28} {:<24} {:<10}", "ROOM ID", "NAME", "EXPERTS");
                    for r in &rooms {
                        let count = r["participant_expert_ids"].as_array().map_or(0, Vec::len);
                        println!(
                            "{:<28} {:<24} {:<10}",
                            r["id"].as_str().unwrap_or(""),
                            r["name"].as_str().unwrap_or(""),
                            count
                        );
                    }
                }
            }
            Ok(0)
        }
        "room-show" | "show" => {
            let rid = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or("usage: nola agent room-show <room_id> [--json]")?;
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
                println!("Room ID   : {}", rm["id"].as_str().unwrap_or(rid));
                println!("Name      : {}", rm["name"].as_str().unwrap_or(""));
                println!("Revision  : {}", val["revision"]);
                if let Some(parts) = rm["participants"].as_array() {
                    println!("Participants ({}):", parts.len());
                    for p in parts {
                        println!(
                            "  - {} ({}) active={}",
                            p["display_name"].as_str().unwrap_or(""),
                            p["agent_id"].as_str().unwrap_or(""),
                            p["active"]
                        );
                    }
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
                return Err("usage: nola agent room-create --name <name> [--experts <id1,id2>] [--workspace <path>]".into());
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
                println!(
                    "Created Agent Room '{}' (id: {})",
                    rm["name"].as_str().unwrap_or(&name),
                    rm["id"].as_str().unwrap_or("")
                );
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
            let orch = ExternalAgentOrchestrator::new();
            let runs = orch.list_runs_for_conversation(store, conv.as_deref());
            if out_json {
                println!("{}", json!({ "runs": runs, "count": runs.len() }));
            } else if runs.is_empty() {
                println!("No External Agent Orchestration runs found.");
            } else {
                println!("{:<32} {:<14} {:<16}", "RUN ID", "STATUS", "BACKEND");
                for r in &runs {
                    println!(
                        "{:<32} {:<14} {:<16}",
                        r["id"].as_str().or_else(|| r["run_id"].as_str()).unwrap_or(""),
                        r["status"].as_str().unwrap_or(""),
                        r["backend"].as_str().unwrap_or("mixed")
                    );
                }
            }
            Ok(0)
        }
        "orch-diff" | "diff" => {
            let work_id = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or("usage: nola agent orch-diff <work_id> [--json]")?;
            let orch = ExternalAgentOrchestrator::new();
            let report = orch.inspect_work_diff(store, work_id)?;
            if out_json {
                println!("{}", serde_json::to_value(&report).unwrap_or_else(|_| json!({})));
            } else {
                println!("Work ID : {}", report.work_id);
                println!("Branch  : {}", report.branch.as_deref().unwrap_or("-"));
                if !report.diff_stat.is_empty() {
                    println!("{}", report.diff_stat);
                }
                if !report.diff_patch.is_empty() {
                    println!("{}", report.diff_patch);
                }
            }
            Ok(0)
        }
        "orch-cancel" | "cancel" => {
            let run_id = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or("usage: nola agent orch-cancel <run_id> [--json]")?;
            let orch = ExternalAgentOrchestrator::new();
            let val = orch.cancel_run(store, run_id)?;
            if out_json {
                println!("{val}");
            } else {
                println!("Cancelled orchestration run {run_id}.");
            }
            Ok(0)
        }
        other => Err(format!(
            "unknown agent subcommand '{other}' (expected status|bots|experts|templates|rooms|room-show|room-create|orch|orch-diff|orch-cancel)"
        )),
    }
}
