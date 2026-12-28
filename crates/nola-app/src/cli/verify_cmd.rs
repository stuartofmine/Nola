// SPDX-License-Identifier: AGPL-3.0-only
//! `nola verify` (alias `nola nodes`) CLI subcommand for Heterogeneous Verify Runtime inspection & pairing.

use nola_store::Store;
use nola_types::now_ms;
use serde_json::{json, Value};

use crate::relay::cmd_relay_pair_create;
use crate::verify_runtime::{
    cancel_verify_run, get_verify_run_snapshot, issue_scoped_worker_token, list_nodes,
    list_verify_runs_json,
};

const VERIFY_USAGE: &str = "Usage:\n  \
    nola verify nodes [--json]\n  \
    nola verify runs [--conversation <id>] [--limit <n>] [--json]\n  \
    nola verify show <run_id> [--json]\n  \
    nola verify cancel <run_id> [--json]\n  \
    nola verify pair [--relay | --lan] [--os <auto|windows|macos|linux>] [--cap <default|gui|headless>] [--model-source <host|worker|delegated>] [--name <node_id>] [--host <ip:port>] [--json]";

pub(super) fn handle_verify_cmd(
    store: &Store,
    args: &[String],
    json_mode: bool,
) -> Result<u8, String> {
    let sub = args.first().map(String::as_str).unwrap_or("nodes");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };
    let out_json = json_mode || rest.iter().any(|a| a == "--json");

    match sub {
        "help" | "--help" | "-h" => {
            println!("{VERIFY_USAGE}");
            Ok(0)
        }
        "nodes" | "ls" | "list" => {
            let now = now_ms();
            let nodes = list_nodes(store);
            if out_json {
                let rows: Vec<Value> = nodes
                    .iter()
                    .map(|n| {
                        let mut v = serde_json::to_value(n).unwrap_or_else(|_| json!({}));
                        v["online"] = json!(n.is_online(now));
                        v
                    })
                    .collect();
                println!("{}", json!({ "nodes": rows, "count": rows.len() }));
            } else if nodes.is_empty() {
                println!("No heterogeneous verify worker nodes registered yet.");
                println!("Pair a cross-network worker: nola verify pair --relay --os auto");
            } else {
                println!(
                    "{:<20} {:<10} {:<8} {:<18} {:<10}",
                    "NODE", "OS", "STATE", "CAPS", "SLOTS"
                );
                for n in &nodes {
                    let state = if n.is_online(now) { "online" } else { "offline" };
                    let caps = if n.capabilities.is_empty() {
                        "default".to_string()
                    } else {
                        n.capabilities.join(",")
                    };
                    println!(
                        "{:<20} {:<10} {:<8} {:<18} {}/{}",
                        n.node_id, n.os, state, caps, n.busy_slots, n.max_slots
                    );
                }
            }
            Ok(0)
        }
        "runs" => {
            let mut conv: Option<String> = None;
            let mut limit: usize = 20;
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
                    "--limit" | "-n" => {
                        i += 1;
                        limit = rest
                            .get(i)
                            .ok_or("missing value for --limit")?
                            .parse()
                            .map_err(|_| "invalid --limit")?;
                    }
                    "--json" => {}
                    other => return Err(format!("unknown flag '{other}'")),
                }
                i += 1;
            }
            let payload = list_verify_runs_json(store, conv.as_deref());
            let runs: Vec<Value> = payload["runs"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .take(limit)
                .collect();
            if out_json {
                println!("{}", json!({ "runs": runs, "count": runs.len() }));
            } else if runs.is_empty() {
                println!("No heterogeneous verify runs found.");
            } else {
                println!("{:<36} {:<18} {:<6} {:<6}", "RUN ID", "PHASE", "EPOCH", "JOBS");
                for entry in &runs {
                    let run = &entry["run"];
                    let jobs_len = entry["jobs"].as_array().map_or(0, Vec::len);
                    println!(
                        "{:<36} {:<18} {:<6} {:<6}",
                        run["run_id"].as_str().unwrap_or(""),
                        run["phase"].as_str().unwrap_or(""),
                        run["epoch"].as_u64().unwrap_or(0),
                        jobs_len
                    );
                }
            }
            Ok(0)
        }
        "show" | "get" => {
            let run_id = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or("usage: nola verify show <run_id> [--json]")?;
            let snap = get_verify_run_snapshot(store, run_id).map_err(|(_, m)| m)?;
            if out_json {
                println!("{snap}");
            } else {
                let run = &snap["run"];
                println!("Run ID       : {}", run["run_id"].as_str().unwrap_or(""));
                println!("Phase        : {}", run["phase"].as_str().unwrap_or(""));
                println!("Epoch        : {}", run["epoch"]);
                println!("Snapshot OID : {}", run["snapshot_oid"].as_str().unwrap_or(""));
                if let Some(jobs) = snap["jobs"].as_array() {
                    println!("Jobs ({}):", jobs.len());
                    for j in jobs {
                        let status = j["status"].as_str().unwrap_or("");
                        let os = j["target_os"].as_str().unwrap_or("");
                        let cap = j["target_cap"].as_str().unwrap_or("");
                        let node = j["claimed_by_node_id"].as_str().unwrap_or("-");
                        let exit = j["exit_code"]
                            .as_i64()
                            .map(|c| c.to_string())
                            .unwrap_or_else(|| "-".to_string());
                        println!(
                            "  - {} [{}] target={}:{} node={} exit={}",
                            j["job_id"].as_str().unwrap_or(""),
                            status,
                            os,
                            cap,
                            node,
                            exit
                        );
                    }
                }
            }
            Ok(0)
        }
        "cancel" => {
            let run_id = rest
                .iter()
                .find(|a| !a.starts_with('-'))
                .ok_or("usage: nola verify cancel <run_id> [--json]")?;
            let (run, cancelled) = cancel_verify_run(store, run_id).map_err(|(_, m)| m)?;
            if out_json {
                println!(
                    "{}",
                    json!({ "ok": true, "run": run, "cancelled_jobs": cancelled })
                );
            } else {
                println!(
                    "Cancelled verify run {} ({} active job(s) stopped).",
                    run.run_id, cancelled
                );
            }
            Ok(0)
        }
        "pair" => {
            let mut mode = "relay";
            let mut os = "auto".to_string();
            let mut caps: Vec<String> = Vec::new();
            let mut model_source = "host".to_string();
            let mut node_name: Option<String> = None;
            let mut host_addr: Option<String> = None;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--relay" => mode = "relay",
                    "--lan" | "--direct" => mode = "lan",
                    "--os" => {
                        i += 1;
                        os = rest.get(i).ok_or("missing value for --os")?.clone();
                    }
                    "--cap" | "--capability" => {
                        i += 1;
                        caps.push(rest.get(i).ok_or("missing value for --cap")?.clone());
                    }
                    "--model-source" => {
                        i += 1;
                        model_source = rest
                            .get(i)
                            .ok_or("missing value for --model-source")?
                            .clone();
                    }
                    "--name" | "--node-id" | "--label" => {
                        i += 1;
                        node_name = Some(rest.get(i).ok_or("missing value for --name")?.clone());
                    }
                    "--host" => {
                        i += 1;
                        host_addr = Some(rest.get(i).ok_or("missing value for --host")?.clone());
                        mode = "lan";
                    }
                    "--json" => {}
                    other => return Err(format!("unknown flag '{other}'")),
                }
                i += 1;
            }
            if caps.is_empty() {
                caps.push("default".to_string());
            }
            if mode == "relay" {
                let mut payload = json!({
                    "role": "worker",
                    "os": os,
                    "allowed_caps": caps,
                    "model_source": model_source,
                    "auto_enable": true,
                });
                if let Some(ref name) = node_name {
                    payload["label"] = json!(name);
                    payload["node_id"] = json!(name);
                }
                let val = cmd_relay_pair_create(store, &payload).map_err(|(_, m)| m)?;
                if out_json {
                    println!("{val}");
                } else {
                    println!("Cross-Network E2EE Relay Worker Pairing Created");
                    println!("Node ID      : {}", val["worker_node_id"].as_str().unwrap_or(""));
                    println!("Target OS    : {}", val["worker_os"].as_str().unwrap_or("auto"));
                    println!("Model Source : {}", val["worker_model_source"].as_str().unwrap_or("host"));
                    println!("Room ID      : {}", val["room_id"].as_str().unwrap_or(""));
                    println!(
                        "\nmacOS / Linux:\n  {}",
                        val["worker_posix_command"].as_str().unwrap_or("")
                    );
                    println!(
                        "\nWindows (PowerShell):\n  {}",
                        val["worker_powershell_command"].as_str().unwrap_or("")
                    );
                }
                Ok(0)
            } else {
                let target_os = if os.eq_ignore_ascii_case("auto") {
                    "auto"
                } else {
                    os.as_str()
                };
                let label = node_name.unwrap_or_else(|| {
                    format!(
                        "{}-worker",
                        if target_os == "auto" { "lan" } else { target_os }
                    )
                });
                let secure_source = match model_source.to_ascii_lowercase().as_str() {
                    "delegated" => Some("delegated".to_string()),
                    "worker" => Some("worker".to_string()),
                    _ => None,
                };
                let (token, rec) = issue_scoped_worker_token(
                    store,
                    &label,
                    target_os,
                    caps,
                    secure_source,
                )
                .map_err(|(_, m)| m)?;
                let host = host_addr.unwrap_or_else(|| "https://<HOST_IP>:5001".to_string());
                let cmd = format!(
                    "nola worker --host {} --token {} --model-source {}",
                    host, token, model_source
                );
                if out_json {
                    println!(
                        "{}",
                        json!({
                            "ok": true,
                            "mode": "lan",
                            "token_id": rec.token_id,
                            "node_id": rec.node_id,
                            "os": rec.os,
                            "allowed_caps": rec.allowed_caps,
                            "token": token,
                            "command": cmd,
                        })
                    );
                } else {
                    println!("LAN Direct Worker Token Issued");
                    println!("Node ID   : {}", rec.node_id);
                    println!("Target OS : {}", rec.os);
                    println!("Command   : {cmd}");
                }
                Ok(0)
            }
        }
        other => Err(format!(
            "unknown verify subcommand '{other}' (expected nodes|runs|show|cancel|pair)"
        )),
    }
}
