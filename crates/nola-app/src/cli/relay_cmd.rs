// SPDX-License-Identifier: AGPL-3.0-only
//! `nola relay` CLI subcommand for RFC-002 Distributed Relay management, QR pairing & loopback tunnel.

use std::io::{BufRead, BufReader, IsTerminal, Read};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use nola_store::Store;
use serde_json::{json, Value};

use super::output::{command_for, facts, say, say_with, text, translate};
use crate::relay::{
    cmd_relay_configure, cmd_relay_pair_create, cmd_relay_pair_revoke, cmd_relay_status,
    local_proxy::RelayClientTunnel, parse_relay_pairing_url,
};

pub(super) fn handle_relay_cmd(store: &Store, args: &[String], json_mode: bool) -> Result<u8, String> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let rest = if args.is_empty() { &[][..] } else { &args[1..] };

    match sub {
        // Links the official account. The person agrees in a browser, which then comes back to this computer.
        "account" => {
            use crate::relay::{account_link_proof, clear_account_link, complete_account_link};
            use nola_mcp::loopback::{Loopback, Visit};
            let account = || cmd_relay_status(store, None).map(|status| status["account"].clone()).map_err(|(_, m)| m);
            match rest.iter().map(String::as_str).find(|arg| *arg != "--json") {
                Some("--forget") => {
                    clear_account_link(store).map_err(|(_, m)| m)?;
                    if super::output::for_programs() { println!("{}", account()?); } else { println!("{}", say("This computer no longer uses an official account.")); }
                    return Ok(0);
                }
                Some(other) => return Err(format!("unexpected argument '{other}'. Run 'nola help relay' for usage.")),
                None => {}
            }
            let browser = Loopback::open(&[0]).map_err(|e| e.to_string())?;
            let link = account_link_proof(store, Some("tab"), Some(&format!("http://127.0.0.1:{}/", browser.port())))?;
            eprintln!("{}\n  {}", translate("Open this address to sign in:"), text(&link["authorize_url"], ""));
            let (stop, pasted) = (Arc::new(AtomicBool::new(false)), Arc::new(std::sync::Mutex::new(None)));
            if std::io::stdin().is_terminal() {
                eprintln!("{}", translate("If the browser is on another computer, paste the address where it ends here:"));
                let (stop, pasted) = (Arc::clone(&stop), Arc::clone(&pasted));
                std::thread::spawn(move || for line in std::io::stdin().lock().lines().map_while(Result::ok) {
                    if line.trim().is_empty() { continue; }
                    *pasted.lock().unwrap_or_else(|e| e.into_inner()) = Some(line);
                    return stop.store(true, Ordering::SeqCst);
                });
            }
            let finish = |address: &str| complete_account_link(store, &json!({"callback": address})).map_err(|(_, m)| m);
            let came = browser.wait(Duration::from_secs(900), &stop, |address| {
                if address.path() != "/" { return Visit::Other(404); }
                let done = finish(address.as_str());
                let page = crate::signin_page::answer(200, done == Ok(true), None);
                Visit::Done(done, page)
            });
            let typed = pasted.lock().unwrap_or_else(|e| e.into_inner()).take();
            match came.or_else(|| typed.map(|address| finish(&address))) {
                Some(Ok(true)) if super::output::for_programs() => println!("{}", account()?),
                Some(Ok(true)) => println!("{}", say_with("Linked to {account}.", &[("{account}", account()?["account_label"].as_str().unwrap_or(say("Official account")))])),
                Some(Ok(false)) => return Err("the account was not linked".into()),
                Some(Err(why)) => return Err(why),
                None => return Err("nobody came back from the browser".into()),
            }
            Ok(0)
        }
        "status" => {
            let val = cmd_relay_status(store, None).map_err(|(_, m)| m)?;
            if json_mode || rest.iter().any(|a| a == "--json") {
                println!("{val}");
            } else {
                let relays: Vec<&str> = val["relays"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                let acct_linked = val["account"]["linked"].as_bool().unwrap_or(false);
                let acct_label = val["account"]["account_label"].as_str().unwrap_or("");
                let acct_text = if acct_linked && !acct_label.is_empty() {
                    format!("{} ({acct_label})", say("linked"))
                } else if acct_linked {
                    say("linked").to_owned()
                } else {
                    say("not linked").to_owned()
                };
                let total_mb = val["traffic"]["today_total_bytes"].as_u64().unwrap_or(0) as f64 / 1_000_000.0;
                let limit_mb = val["traffic"]["official_daily_limit_bytes"].as_u64().unwrap_or(100_000_000) as f64 / 1_000_000.0;
                let traffic_text = if val["using_official_relays"].as_bool().unwrap_or(true) {
                    format!("{total_mb:.2} MB / {limit_mb:.0} MB")
                } else {
                    format!("{total_mb:.2} MB")
                };
                facts(&[
                    ("Remote access", say(if val["enabled"] == true { "on" } else { "off" }).to_owned()),
                    ("Room", text(&val["room_id"], "")), ("Epoch", val["epoch"].to_string()), ("App address", text(&val["app_url"], "")),
                    ("Relays", relays.join(if json_mode || !std::io::stdout().is_terminal() { ", " } else { "\n" })),
                    ("Official account", acct_text),
                    ("Today relay traffic", traffic_text),
                    ("Paired devices", val["paired_devices"].as_array().map_or(0, Vec::len).to_string()),
                ]);
            }
            Ok(0)
        }
        "enable" | "disable" => {
            let enabled = sub == "enable";
            let mut payload = json!({ "enabled": enabled });
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--relays" => {
                        i += 1;
                        let raw = rest.get(i).ok_or("missing value for --relays")?;
                        let list: Vec<String> = raw
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        payload["relays"] = json!(list);
                    }
                    "--app-url" => {
                        i += 1;
                        let raw = rest.get(i).ok_or("missing value for --app-url")?;
                        payload["app_url"] = json!(raw);
                    }
                    "--reset-relays" => {
                        payload["reset_relays"] = json!(true);
                    }
                    "--json" => {}
                    other => return Err(format!("unknown flag '{other}'")),
                }
                i += 1;
            }
            let val = cmd_relay_configure(store, &payload).map_err(|(_, m)| m)?;
            if json_mode || rest.iter().any(|a| a == "--json") {
                println!("{val}");
            } else {
                let text = if enabled { "Remote access is on. Room: {id}" } else { "Remote access is off. Room: {id}" };
                println!("{}", say_with(text, &[("{id}", val["room_id"].as_str().unwrap_or(""))]));
            }
            Ok(0)
        }
        "pair" => {
            let mut payload = json!({ "role": "mobile", "auto_enable": true });
            let mut i = 0;
            let mut out_json = json_mode;
            let mut force_qr = false;
            let mut caps: Vec<String> = Vec::new();
            while i < rest.len() {
                match rest[i].as_str() {
                    "--role" => {
                        i += 1;
                        payload["role"] = json!(rest.get(i).ok_or("missing value for --role")?);
                    }
                    "--label" | "--node-id" => {
                        i += 1;
                        let v = rest.get(i).ok_or("missing value for --label")?;
                        payload["label"] = json!(v);
                        payload["node_id"] = json!(v);
                    }
                    "--app-url" => {
                        i += 1;
                        payload["app_url"] = json!(rest.get(i).ok_or("missing value for --app-url")?);
                    }
                    "--os" => {
                        i += 1;
                        payload["os"] = json!(rest.get(i).ok_or("missing value for --os")?);
                    }
                    "--cap" | "--capability" => {
                        i += 1;
                        caps.push(rest.get(i).ok_or("missing value for --cap")?.clone());
                    }
                    "--model-source" => {
                        i += 1;
                        payload["model_source"] =
                            json!(rest.get(i).ok_or("missing value for --model-source")?);
                    }
                    "--qr" => force_qr = true,
                    "--ttl" => {
                        i += 1;
                        let secs: u64 = rest
                            .get(i)
                            .ok_or("missing value for --ttl")?
                            .parse()
                            .map_err(|_| "invalid --ttl seconds")?;
                        payload["ttl_seconds"] = json!(secs);
                    }
                    "--json" => out_json = true,
                    other => return Err(format!("unknown flag '{other}'")),
                }
                i += 1;
            }
            if !caps.is_empty() {
                payload["allowed_caps"] = json!(caps);
            }
            let val = cmd_relay_pair_create(store, &payload).map_err(|(_, m)| m)?;
            if out_json {
                println!("{val}");
            } else {
                let is_worker = val["role"] == "worker";
                if (!is_worker || force_qr) && val["qr_terminal"].is_string() {
                    if let Some(qr_txt) = val["qr_terminal"].as_str() {
                        println!("{qr_txt}");
                    }
                }
                if is_worker {
                    facts(&[
                        ("Computer", text(&val["worker_node_id"], "")), ("System", text(&val["worker_os"], "auto")),
                        ("Device", text(&val["device_id"], "")), ("Room", text(&val["room_id"], "")),
                    ]);
                    println!("\n{}", say("Run this on the other computer:"));
                    command_for("macOS / Linux", &text(&val["worker_posix_command"], ""));
                    command_for("Windows (PowerShell)", &text(&val["worker_powershell_command"], ""));
                } else {
                    println!("{}\n", say("Scan the code with your phone, or open the link there."));
                    facts(&[("Device", text(&val["device_id"], "")), ("Room", text(&val["room_id"], "")), ("Link", text(&val["pairing_url"], ""))]);
                }
            }
            Ok(0)
        }
        "revoke" => {
            let mut payload = json!({});
            if rest.iter().any(|a| a == "--rotate-room") {
                payload["rotate_identity"] = json!(true);
            } else if let Some(dev_id) = rest.first().filter(|a| !a.starts_with('-')) {
                payload["device_id"] = json!(dev_id);
            } else {
                return Err("usage: nola relay revoke <device_id> | --rotate-room".into());
            }
            let val = cmd_relay_pair_revoke(store, &payload).map_err(|(_, m)| m)?;
            if json_mode || rest.iter().any(|a| a == "--json") {
                println!("{val}");
            } else {
                super::output::print_value(&val);
            }
            Ok(0)
        }
        "connect" => {
            let mut port: u16 = 0;
            let mut out_json = json_mode;
            let mut use_stdin = false;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--stdin" => use_stdin = true,
                    "--port" => {
                        i += 1;
                        port = rest
                            .get(i)
                            .ok_or("missing --port")?
                            .parse()
                            .map_err(|_| "invalid --port")?;
                    }
                    "--json" => out_json = true,
                    other => return Err(format!("unknown flag '{other}'")),
                }
                i += 1;
            }
            if !use_stdin {
                return Err("provide the relay pairing URL via --stdin (never argv)".into());
            }
            if std::io::stdin().is_terminal() {
                eprint!("{}", translate("Paste the pairing link and press Enter: "));
                let _ = std::io::Write::flush(&mut std::io::stderr());
            }
            let mut raw = String::new();
            BufReader::new(std::io::stdin())
                .take(8193)
                .read_line(&mut raw)
                .map_err(|e| format!("read stdin: {e}"))?;
            if raw.trim().is_empty() {
                return Err("no relay pairing URL provided on stdin".into());
            }
            let parsed = parse_relay_pairing_url(raw.trim())?;
            let vault = crate::config::open_vault_for_store(store)?;
            let tunnel = RelayClientTunnel::start_in(parsed, port, &vault)?;
            let info = tunnel.info_json("cli");
            if out_json {
                println!("{info}");
            } else {
                println!("{}", say_with("Connected. Open {url} on this computer. Ctrl+C disconnects.", &[("{url}", &tunnel.local_origin)]));
                facts(&[("Room", tunnel.session.pairing.room_id.clone()), ("Relay", tunnel.session.active_relay_url().to_string())]);
            }
            let stop = Arc::new(AtomicBool::new(false));
            #[cfg(unix)]
            {
                for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
                    let _ = signal_hook::flag::register(sig, Arc::clone(&stop));
                }
            }
            while !stop.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(150));
            }
            tunnel.stop();
            Ok(0)
        }
        other => Err(format!(
            "unknown relay subcommand '{other}' (expected status|account|enable|disable|pair|revoke|connect)"
        )),
    }
}
