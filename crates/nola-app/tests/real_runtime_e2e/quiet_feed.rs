// SPDX-License-Identifier: AGPL-3.0-only
//! Signs of life are not news. A phone and a worker stay connected through a real
//! relay, nobody does anything, and no page may be told to read again.
use super::{isolated_conversation_web, spawn_local_nats_ws_broker, ChildGuard};
use serde_json::{json, Value};
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[test]
fn connected_devices_do_not_wake_every_page_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir(home.join("ws")).unwrap();
    let (_host, http, base) = isolated_conversation_web(&home, &home.join("host.db"), &home.join("ws"));
    let post = |path: &str, body: Value| -> Value {
        http.post(format!("{base}{path}")).header("Origin", &base).json(&body).send().unwrap().json().unwrap()
    };
    let get = |path: &str| -> Value { http.get(format!("{base}{path}")).send().unwrap().json().unwrap() };
    let (relay, _relay_stop) = spawn_local_nats_ws_broker();
    post("/api/relay/config", json!({"enabled": true, "relays": [relay]}));
    let invite = |body: Value| post("/api/relay/pairings", body)["pairing_url"].as_str().unwrap().to_owned() + "\n";
    std::thread::sleep(Duration::from_secs(1));
    let mut worker = ChildGuard(Command::new(env!("CARGO_BIN_EXE_nola")).args(["worker", "--relay-stdin"]).current_dir(home.join("ws"))
        .env("HOME", home.join("worker")).env("NOLA_DB_PATH", home.join("worker.db")).env("NOLA_VAULT_PATH", home.join("worker.json"))
        .stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap());
    let worker_os = if cfg!(target_os = "macos") { "macos" } else if cfg!(target_os = "windows") { "windows" } else { "linux" };
    worker.0.stdin.take().unwrap().write_all(invite(json!({"role": "worker", "os": worker_os, "label": "worker-1"})).as_bytes()).unwrap();
    let (_phone, tunnel) = super::relay_outages::phone_program(&home, &invite(json!({"role": "mobile"})));
    let ask = |path: &str| -> Value {
        http.get(format!("{}{path}", tunnel["local_origin"].as_str().unwrap())).bearer_auth(tunnel["local_access_token"].as_str().unwrap())
            .timeout(Duration::from_secs(40)).send().unwrap().json().unwrap()
    };
    let online = |up: bool| {
        let until = Instant::now() + Duration::from_secs(70);
        while get("/api/verify/nodes")["host"]["online_nodes"] != u64::from(up) {
            assert!(Instant::now() < until, "worker online={up}: {}", get("/api/verify/nodes"));
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    online(true);
    std::thread::sleep(Duration::from_secs(3));

    // The phone follows the computer as every client does: wait, and read again what changed.
    let mut cursor = ask("/api/changes")["cursor"].as_str().unwrap().to_owned();
    let (began, mut woken) = (Instant::now(), 0);
    let before = get("/api/relay/status")["traffic"]["today_total_bytes"].as_u64().unwrap();
    while began.elapsed() < Duration::from_secs(25) {
        let change = ask(&format!("/api/changes?cursor={}&wait_ms=3000", cursor.replace('~', "%7E")));
        cursor = change["cursor"].as_str().unwrap().to_owned();
        if change["topics"].as_array().unwrap().iter().any(|topic| topic == "devices") {
            woken += 1;
            ask("/api/verify/nodes");
            get("/api/relay/status");
        }
    }
    let status = get("/api/relay/status");
    let used = status["traffic"]["today_total_bytes"].as_u64().unwrap() - before;
    eprintln!("idle for {:?}: woken {woken} times, {used} bytes over the relay", began.elapsed());
    assert_eq!(woken, 0, "an idle phone was told {woken} times that devices changed");
    assert!(status["paired_devices"].as_array().unwrap().iter().all(|device| device["last_seen_ms"].as_i64() > Some(0)), "{status}");

    // A worker that slept and came back is news, and so is one that is removed.
    let mut told = || {
        let change = ask(&format!("/api/changes?cursor={}&wait_ms=15000", cursor.replace('~', "%7E")));
        cursor = change["cursor"].as_str().unwrap().to_owned();
        change["topics"].as_array().unwrap().iter().any(|topic| topic == "devices")
    };
    let signal = |name: &str| assert!(Command::new("kill").args([name, &worker.0.id().to_string()]).status().unwrap().success());
    signal("-STOP");
    online(false);
    assert!(!told());
    signal("-CONT");
    online(true);
    assert!(told());
    let device = status["paired_devices"].as_array().unwrap().iter().find(|device| device["role"] == "worker").unwrap();
    post(&format!("/api/relay/pairings/{}/revoke", device["device_id"].as_str().unwrap()), json!({}));
    assert!(told());
}

/// Nola looks at a new MCP server by itself and writes down what it saw. A page is told once and reads
/// once, moments after it read the list before. It must not get the answer from before.
#[test]
fn a_page_that_is_told_of_a_change_reads_the_new_answer_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir(home.join("ws")).unwrap();
    let (_host, http, base) = isolated_conversation_web(&home, &home.join("host.db"), &home.join("ws"));
    let get = |path: &str| -> Value { http.get(format!("{base}{path}")).send().unwrap().json().unwrap() };
    // A page asks for the feed while it loads. What changed in between is in the first answer.
    let first = || get("/api/changes")["topics"].to_string();
    assert!(!first().contains("data_sources"));
    let source = json!({"name": "notes", "kind": "folder", "location": home.join("ws")});
    let saved = http.post(format!("{base}/api/data-sources")).header("Origin", &base).json(&source).send().unwrap();
    assert!(saved.status().is_success(), "{}", saved.text().unwrap());
    assert!(first().contains("data_sources"));
    for round in 0..3 {
        let id = format!("broken_{round}");
        let server = || get("/api/agent/settings?view=capabilities")["mcp_servers"].as_array().unwrap().iter().find(|server| server["id"] == id.as_str()).cloned();
        let mut cursor = get("/api/changes")["cursor"].as_str().unwrap().to_owned();
        let added = http.post(format!("{base}/api/mcp")).header("Origin", &base)
            .json(&json!({"id": id, "name": id, "transport": "stdio", "command": "false", "args": []})).send().unwrap();
        assert!(added.status().is_success(), "{}", added.text().unwrap());
        let mut shown = server();
        while shown.as_ref().is_none_or(|server| server["availability"] != "unavailable") {
            let change = get(&format!("/api/changes?cursor={}&wait_ms=6000", cursor.replace('~', "%7E")));
            assert!(!change["topics"].as_array().unwrap().is_empty(), "nothing more was announced, and the page still shows {shown:?}");
            cursor = change["cursor"].as_str().unwrap().to_owned();
            if change["topics"].as_array().unwrap().iter().any(|topic| topic == "capabilities") { shown = server(); }
        }
    }
}
