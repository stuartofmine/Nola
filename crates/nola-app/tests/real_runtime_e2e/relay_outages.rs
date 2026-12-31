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
    let mut child = ChildGuard(Command::new(env!("CARGO_BIN_EXE_nola")).args(["relay", "connect", "--stdin", "--json"])
        .env("HOME", home.join("phone")).env("NOLA_DB_PATH", home.join("phone.db")).env("NOLA_VAULT_PATH", home.join("phone.json"))
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap());
    std::thread::sleep(Duration::from_secs(1));
    child.0.stdin.take().unwrap().write_all(invitation.as_bytes()).unwrap();
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let tunnel: Value = serde_json::from_str(&line).unwrap();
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
