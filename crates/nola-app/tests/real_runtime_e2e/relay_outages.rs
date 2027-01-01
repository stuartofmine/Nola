// SPDX-License-Identifier: AGPL-3.0-only
//! A relay connection that goes away without a word, as after sleep or a change of
//! network. Real host and phone programs, each behind a cable that can go dead.
use super::{isolated_conversation_web, spawn_local_nats_ws_broker, ChildGuard};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Raising the counter silences every open connection but closes none. New ones work.
fn cable(relay: &str) -> (String, Arc<AtomicUsize>) {
    let to = relay.trim_start_matches("ws://").trim_end_matches("/ws").to_owned();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("ws://{}/ws", listener.local_addr().unwrap());
    let cuts = Arc::new(AtomicUsize::new(0));
    let seen = Arc::clone(&cuts);
    std::thread::spawn(move || for near in listener.incoming().flatten() {
        let Ok(far) = TcpStream::connect(&to) else { continue };
        let born = seen.load(Ordering::SeqCst);
        for (mut from, mut into) in [(near.try_clone().unwrap(), far.try_clone().unwrap()), (far, near)] {
            let seen = Arc::clone(&seen);
            std::thread::spawn(move || {
                let mut chunk = [0u8; 16 * 1024];
                while let Ok(n) = from.read(&mut chunk) {
                    if n == 0 { break; }
                    while seen.load(Ordering::SeqCst) != born { std::thread::sleep(Duration::from_secs(1)); }
                    if into.write_all(&chunk[..n]).is_err() { break; }
                }
            });
        }
    });
    (address, cuts)
}

/// Another program on this computer, which stands for a phone. Returns where it answers.
pub(super) fn phone_program(home: &std::path::Path, invitation: &str) -> (ChildGuard, Value) {
    let mut child = ChildGuard(Command::new(env!("CARGO_BIN_EXE_nola")).args(["relay", "connect", "--stdin", "--json"])
        .env("HOME", home.join("phone")).env("NOLA_DB_PATH", home.join("phone.db")).env("NOLA_VAULT_PATH", home.join("phone.json"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
    child.0.stdin.take().unwrap().write_all(invitation.as_bytes()).unwrap();
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    (child, serde_json::from_str(&line).unwrap_or_else(|e| panic!("the phone did not connect: {e}: {line:?}")))
}

#[test]
fn a_dead_relay_connection_is_noticed_and_no_request_is_lost_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir(home.join("ws")).unwrap();
    let (_host, http, base) = isolated_conversation_web(&home, &home.join("host.db"), &home.join("ws"));
    let post = |path: &str, body: Value| -> Value {
        http.post(format!("{base}{path}")).header("Origin", &base).json(&body).send().unwrap().json().unwrap()
    };
    let (relay, _relay_stop) = spawn_local_nats_ws_broker();
    let ((computer, computer_cuts), (phone, phone_cuts)) = (cable(&relay), cable(&relay));

    post("/api/relay/config", json!({"enabled": true, "relays": [computer]}));
    let invitation = post("/api/relay/pairings", json!({"role": "mobile"}))["pairing_url"].as_str().unwrap().to_owned();
    let relays = nola_app::relay::crypto::base64url_encode(phone.as_bytes());
    let invitation = format!("{}&relays={relays}\n", invitation.split("&relays=").next().unwrap());
    std::thread::sleep(Duration::from_secs(1));
    let (_phone, tunnel) = phone_program(&home, &invitation);
    let ask = |post: Option<&str>| {
        let url = format!("{}/api/chat/conversations", tunnel["local_origin"].as_str().unwrap());
        let request = match post { Some(title) => http.post(url).json(&json!({"title": title})), None => http.get(url) };
        let started = Instant::now();
        let reply = request.bearer_auth(tunnel["local_access_token"].as_str().unwrap()).timeout(Duration::from_secs(70)).send().unwrap();
        (reply.status().as_u16(), started.elapsed(), reply.text().unwrap())
    };
    assert_eq!(ask(None).0, 200);

    // The phone changes its network. Its next question is answered over a new connection.
    std::thread::sleep(Duration::from_secs(6));
    phone_cuts.fetch_add(1, Ordering::SeqCst);
    let (status, took, body) = ask(None);
    assert_eq!(status, 200, "{body}");
    assert!(took < Duration::from_secs(20), "the phone needed {took:?} to leave the dead connection");

    // The computer changes its network. What the phone sends meanwhile arrives, and arrives once.
    computer_cuts.fetch_add(1, Ordering::SeqCst);
    let (status, took, body) = ask(Some("SENT_DURING_THE_OUTAGE"));
    assert!((200..300).contains(&status), "after {took:?}: {body}");
    assert!(took < Duration::from_secs(50), "the computer needed {took:?} to come back");
    std::thread::sleep(Duration::from_secs(2));
    let rows: Value = http.get(format!("{base}/api/chat/conversations")).send().unwrap().json().unwrap();
    assert_eq!(rows["conversations"].as_array().unwrap().iter().filter(|c| c["title"] == "SENT_DURING_THE_OUTAGE").count(), 1);
}

/// Relay access that is set up in a terminal counts for the host that already runs.
#[test]
fn a_running_host_follows_the_terminal_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir(home.join("ws")).unwrap();
    let (_host, http, base) = isolated_conversation_web(&home, &home.join("host.db"), &home.join("ws"));
    let (relay, _relay_stop) = spawn_local_nats_ws_broker();
    let terminal = |args: &[&str]| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_nola")).args(["relay"]).args(args).arg("--json").stdin(Stdio::null())
            .env("HOME", &home).env("NOLA_DB_PATH", home.join("host.db")).env("NOLA_VAULT_PATH", home.join("vault.json")).output().unwrap();
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{args:?}: {e}: {}", String::from_utf8_lossy(&out.stderr)))
    };
    terminal(&["enable", "--relays", &relay]);
    let invitation = terminal(&["pair"])["pairing_url"].as_str().unwrap().to_owned() + "\n";
    std::thread::sleep(Duration::from_secs(3));
    let (_phone, tunnel) = phone_program(&home, &invitation);
    let ask = || http.get(format!("{}/api/chat/conversations", tunnel["local_origin"].as_str().unwrap()))
        .bearer_auth(tunnel["local_access_token"].as_str().unwrap()).timeout(Duration::from_secs(20)).send().unwrap().status().as_u16();
    assert_eq!(ask(), 200);

    let status = || -> Value { http.get(format!("{base}/api/relay/status")).send().unwrap().json().unwrap() };
    assert_eq!(status()["relay_health"][0]["connected"], true, "{}", status());
    terminal(&["disable"]);
    std::thread::sleep(Duration::from_secs(3));
    assert_eq!(status()["relay_health"], json!([]));
}

/// The official account is linked from a terminal. The test is the browser that comes back.
#[test]
fn a_terminal_links_the_official_account_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir(home.join("ws")).unwrap();
    let (_host, http, base) = isolated_conversation_web(&home, &home.join("host.db"), &home.join("ws"));
    let terminal = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_nola"));
        command.args(["relay", "account"]).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .env("HOME", &home).env("NOLA_DB_PATH", home.join("host.db")).env("NOLA_VAULT_PATH", home.join("vault.json")).env("NOLA_LOCALE", "en");
        command
    };
    let account = || -> Value { http.get(format!("{base}/api/relay/status")).send().unwrap().json::<Value>().unwrap()["account"].clone() };
    // Starts the command, visits the address it waits on, and returns the page, the exit code and the output.
    let visit = |query: &dyn Fn(&str) -> String| -> (String, bool, String) {
        let mut waiting = ChildGuard(terminal(&["--json"]).spawn().unwrap());
        let mut said = BufReader::new(waiting.0.stderr.take().unwrap()).lines().map_while(Result::ok);
        let portal = said.find_map(|line| url::Url::parse(line.trim()).ok().filter(|url| url.scheme() == "https")).expect("the sign-in address");
        assert_eq!(portal.host_str(), Some("account.nola.top"));
        let back = portal.query_pairs().find(|(key, _)| key == "ret").unwrap().1.into_owned();
        let proof = portal.fragment().unwrap().strip_prefix("tab=").unwrap();
        let page = http.get(format!("{back}{}", query(proof.split('.').nth(2).unwrap()))).send().unwrap().text().unwrap();
        let mut out = String::new();
        waiting.0.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        (page, waiting.0.wait().unwrap().success(), out)
    };
    let (page, ok, out) = visit(&|nonce| format!("?account_linked=1&account_nonce={nonce}&account_label=ann%40example.com"));
    assert!(ok && page.contains("\"ok\":true"), "{out}\n{page}");
    assert_eq!(serde_json::from_str::<Value>(&out).unwrap()["account_label"], "ann@example.com");
    assert_eq!(account()["account_label"], "ann@example.com");
    // An answer to a request that nobody made changes nothing, and neither does a refusal.
    for query in ["?account_linked=1&account_nonce=made-up&account_label=mallory", ""] {
        let (page, ok, _) = visit(&|_| query.to_owned());
        assert!(!ok && page.contains("\"ok\":false"), "{query}: {page}");
        assert_eq!(account()["account_label"], "ann@example.com", "{query}");
    }
    assert!(terminal(&["--forget"]).output().unwrap().status.success());
    assert_eq!(account()["linked"], false);
}
