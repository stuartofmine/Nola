// SPDX-License-Identifier: AGPL-3.0-only
//! Signing in with ChatGPT, against a stand-in for OpenAI: Nola registers under its own name, asks the
//! plan for a reply, renews a token that ends during a task, and ends the session. Once in a real
//! nola web, and once through the bridge of the Mac app.
use super::isolated_conversation_web_with;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const EARLIER_CLIENT: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
type Seen = Arc<Mutex<Vec<(String, String, String)>>>;

fn openssl(args: &[&str], input: &[u8]) -> Vec<u8> {
    let mut child = Command::new("openssl").args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("openssl");
    child.stdin.take().unwrap().write_all(input).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "openssl {args:?}");
    out.stdout
}

/// Answers as the documented service does. Keeps (request line, headers, body) of everything it gets.
fn stand_in(dir: &Path) -> (String, Seen, Arc<Mutex<String>>) {
    let key = dir.join("key.pem");
    let key = key.to_str().unwrap().to_owned();
    openssl(&["genrsa", "-out", &key, "2048"], b"");
    let modulus = String::from_utf8(openssl(&["rsa", "-in", &key, "-noout", "-modulus"], b"")).unwrap();
    let modulus = URL_SAFE_NO_PAD.encode(hex::decode(modulus.trim().trim_start_matches("Modulus=")).unwrap());
    let (seen, nonce) = (Seen::default(), Arc::new(Mutex::new(String::new())));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let (log, expected) = (seen.clone(), nonce.clone());
    std::thread::spawn(move || for stream in listener.incoming() {
        let (Ok(mut stream), log, expected, key, modulus) = (stream, log.clone(), expected.clone(), key.clone(), modulus.clone()) else { continue };
        std::thread::spawn(move || {
            let (mut reader, mut head, mut length) = (BufReader::new(stream.try_clone().unwrap()), String::new(), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 { return; }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") { length = n.trim().parse().unwrap(); }
                if line == "\r\n" { break; }
                head.push_str(&line.to_ascii_lowercase());
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let (first, headers) = head.split_once("\r\n").unwrap();
            let path = first.split(' ').nth(1).unwrap().to_owned();
            log.lock().unwrap().push((path.clone(), headers.to_owned(), body.clone()));
            let turn = log.lock().unwrap().iter().filter(|(p, ..)| p == "/v1/responses").count();
            let (kind, answer) = match path.as_str() {
                "/api/accounts/oauth/token" if body.contains("grant_type=refresh_token") =>
                    ("application/json", json!({"access_token": "second-access", "refresh_token": "second-refresh", "expires_in": 3600, "token_type": "Bearer"}).to_string()),
                "/api/accounts/oauth/token" => {
                    let now = nola_types::now_ms() / 1000;
                    let part = |value: Value| URL_SAFE_NO_PAD.encode(value.to_string());
                    let signed = format!("{}.{}", part(json!({"alg": "RS256", "kid": "k"})), part(json!({
                        "iss": "https://auth.openai.com", "aud": "oaiapp_nola", "sub": "person-1", "email": "ana@example.test",
                        "nonce": *expected.lock().unwrap(), "iat": now, "exp": now + 600})));
                    let signature = URL_SAFE_NO_PAD.encode(openssl(&["dgst", "-sha256", "-sign", &key], signed.as_bytes()));
                    ("application/json", json!({"access_token": "first-access", "refresh_token": "first-refresh", "token_type": "Bearer", "expires_in": 63,
                        "id_token": format!("{signed}.{signature}"), "scope": "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"}).to_string())
                }
                "/.well-known/jwks.json" => ("application/json", json!({"keys": [{"kid": "k", "kty": "RSA", "alg": "RS256", "use": "sig", "n": modulus, "e": "AQAB"}]}).to_string()),
                "/v1/models" => ("application/json", json!({"models": [
                    {"slug": "gpt-6.2-sol", "display_name": "GPT-6.2 Sol", "visibility": "list"},
                    {"slug": "internal", "display_name": "Internal", "visibility": "hide"}]}).to_string()),
                "/v1/responses" => {
                    let event = |kind: &str, mut value: Value| { value["type"] = json!(kind); format!("event: {kind}\ndata: {value}\n\n") };
                    let item = if turn == 1 {
                        // Long enough that the first token must be renewed for the next step.
                        std::thread::sleep(Duration::from_millis(3_500));
                        json!({"type": "function_call", "id": "f", "call_id": "c", "namespace": "nola", "name": "list_files", "arguments": "{\"path\":\".\"}", "status": "completed"})
                    } else {
                        json!({"type": "message", "id": "m", "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": "Hello from the plan."}]})
                    };
                    let mut out = event("response.created", json!({"response": {"id": "r"}}));
                    out += &event("response.output_item.added", json!({"output_index": 0, "item": item}));
                    if turn > 1 { out += &event("response.output_text.delta", json!({"output_index": 0, "item_id": "m", "content_index": 0, "delta": "Hello from the plan."})); }
                    out += &event("response.output_item.done", json!({"output_index": 0, "item": item}));
                    out += &event("response.completed", json!({"response": {"id": "r", "status": "completed", "output": [item], "usage": {"input_tokens": 9, "output_tokens": 3}}}));
                    ("text/event-stream", out)
                }
                _ => ("application/json", "{}".to_owned()),
            };
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}", answer.len());
        });
    });
    (base, seen, nonce)
}

/// Checks the address that the browser would open, and gives (callback address, state).
fn read_address(address: &str, service: &str, nonce: &Mutex<String>) -> (String, String) {
    assert!(address.starts_with(&format!("{service}/api/accounts/authorize?")), "{address}");
    let url = url::Url::parse(address).unwrap();
    let value = |key: &str| url.query_pairs().find(|(name, _)| name == key).map(|(_, value)| value.into_owned()).unwrap_or_default();
    assert_eq!((value("client_id").as_str(), value("agent_name_hint").as_str()), ("dynamic_agent_client", "Nola"));
    *nonce.lock().unwrap() = value("nonce");
    (value("redirect_uri"), value("state"))
}

#[test]
fn nola_signs_in_with_chatgpt_under_its_own_name() {
    let tmp = tempfile::tempdir().unwrap();
    let (home, repo) = (tmp.path().join("home"), tmp.path().join("repo"));
    std::fs::create_dir_all(&home).unwrap(); std::fs::create_dir_all(&repo).unwrap();
    std::fs::write(repo.join("a.txt"), "a").unwrap();
    let (service, seen, nonce) = stand_in(tmp.path());
    // The person used Nola 0.1.9 before, and had chosen a model of the plan.
    let vault = nola_store::Vault::open(home.join("vault.chatgpt-plan.json")).unwrap();
    vault.set_secret("web:chatgpt-plan:v1", &json!({
        "client_id": EARLIER_CLIENT, "subject": "earlier-1", "label": "ana@example.test", "access": "", "refresh": "earlier-refresh", "expires_at": 1,
        "models": [{"slug": "gpt-6.2-sol", "display_name": "GPT-6.2 Sol"}]}).to_string()).unwrap();
    let (_web, http, base) = isolated_conversation_web_with(&home, &home.join("nola.db"), &repo, &[("NOLA_OPENAI_STAND_IN", &service)]);
    let post = |path: &str, body: Value| http.post(format!("{base}{path}")).header("Origin", &base).timeout(Duration::from_secs(60)).json(&body).send().unwrap();
    let status = || http.get(format!("{base}/api/chatgpt-plan/status")).send().unwrap().json::<Value>().unwrap();
    let before = status();
    let choice = before["models"][0]["id"].as_str().unwrap().to_owned();
    let (source, _) = choice.split_once('/').unwrap();
    assert!(post("/api/models/config", json!({"connection_id": source, "model": choice})).status().is_success());

    let started: Value = post("/api/chatgpt-plan/start", json!({})).json().unwrap();
    let (callback, state) = read_address(started["authorizationUrl"].as_str().unwrap(), &service, &nonce);
    let visit = |query: &str| http.get(format!("{callback}?{query}")).send().unwrap().status().as_u16();
    assert_eq!(visit("code=x&client_id=oaiapp_nola&state=stale"), 400, "a page that guesses cannot end the sign-in");
    assert_eq!(visit(&format!("code=x&client_id=oaiapp_nola&state={state}")), 200);
    let signed = status();
    assert_eq!((&signed["state"], &signed["account"], &signed["error"]), (&json!("connected"), &json!("ana@example.test"), &Value::Null), "{signed:#}");
    assert_eq!(signed["models"], json!([{"id": choice, "name": "GPT-6.2 Sol"}]), "the saved choice stays valid, and hidden models stay hidden");
    let token_request = seen.lock().unwrap().iter().find(|(path, ..)| path == "/api/accounts/oauth/token").unwrap().2.clone();
    for part in ["client_id=oaiapp_nola", "code_verifier=", "resource=https%3A%2F%2Fapi.openai.com%2Fv1"] { assert!(token_request.contains(part), "{token_request}"); }

    let made: Value = post("/api/chat/conversations", json!({"title": "plan", "workspace_root": repo})).json().unwrap();
    let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap();
    let reply = post(&format!("/api/chat/conversations/{id}/messages"), json!({"content": "hi", "expert_dispatch": "main_agent"})).text().unwrap();
    assert!(reply.contains("Hello from the plan."), "{reply}");
    let calls: Vec<_> = seen.lock().unwrap().iter().filter(|(path, ..)| path == "/v1/responses").cloned().collect();
    assert_eq!(calls.len(), 2, "{reply}");
    for ((_, headers, body), token) in calls.iter().zip(["first-access", "second-access"]) {
        assert!(headers.contains(&format!("authorization: bearer {token}")), "a task outlives the first token: {headers}");
        assert!(headers.contains("user-agent: nola/") && !headers.contains("codex") && !headers.contains("originator"), "{headers}");
        let body: Value = serde_json::from_str(body).unwrap();
        assert_eq!((&body["stream"], &body["store"], &body["model"]), (&json!(true), &json!(false), &json!("gpt-6.2-sol")));
        for field in ["max_output_tokens", "temperature", "top_p", "metadata", "truncation", "user", "previous_response_id"] { assert!(body.get(field).is_none(), "{field} is not supported"); }
    }

    let ended: Value = post("/api/chatgpt-plan/disconnect", json!({})).json().unwrap();
    assert_eq!((&ended["state"], &ended["remoteRevoked"]), (&json!("signed_out"), &json!(true)));
    let revoked = seen.lock().unwrap().iter().find(|(path, ..)| path == "/api/accounts/oauth/revoke").unwrap().2.clone();
    assert!(revoked.contains("token=second-refresh") && revoked.contains("client_id=oaiapp_nola"), "{revoked}");
    assert!(seen.lock().unwrap().iter().all(|(_, _, body)| !body.contains(EARLIER_CLIENT)), "a new sign-in never uses the client of another app");
}

#[test]
fn the_mac_bridge_uses_the_same_sign_in() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let db = home.join("nola.db");
    let (service, seen, nonce) = stand_in(tmp.path());
    let mut bridge = Command::new(env!("CARGO_BIN_EXE_nola")).args(["model-siwc-bridge", "--database", db.to_str().unwrap()])
        .env("HOME", &home).env("NOLA_DB_PATH", &db).env("NOLA_VAULT_PATH", home.join("vault.json")).env("NOLA_OPENAI_STAND_IN", &service)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let (mut input, mut output) = (bridge.stdin.take().unwrap(), BufReader::new(bridge.stdout.take().unwrap()));
    let mut ask = |kind: &str, request: Value| -> Value {
        writeln!(input, "{}", json!({"request_id": nola_types::new_id(), "type": kind, "request": request})).unwrap();
        let mut line = String::new();
        output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    };
    let account = nola_types::new_id();
    let flow = ask("start", json!({"account_id": account, "display_name": "ChatGPT"}))["flow"].clone();
    let (callback, state) = read_address(flow["authorization_url"].as_str().unwrap(), &service, &nonce);
    let page = reqwest::blocking::get(format!("{callback}?code=x&client_id=oaiapp_nola&state={state}")).unwrap();
    assert_eq!(page.status().as_u16(), 200);
    let until = Instant::now() + Duration::from_secs(10);
    while ask("status", json!({}))["flow"]["phase"] != "authorized" { assert!(Instant::now() < until); std::thread::sleep(Duration::from_millis(40)); }
    let done = ask("finish", json!({}));
    assert_eq!((&done["flow"]["phase"], &done["flow"]["account"]["account"]["state"]), (&json!("committed"), &json!("ready")), "{done:#}");
    let listed = ask("models", json!({"account_id": account, "expected_account_revision": 1}))["result"]["connection"]["document"].clone();
    assert_eq!(listed["connection"]["base_url"], json!(format!("{service}/v1")));
    assert_eq!(listed["catalog"]["models"].as_array().unwrap().iter().map(|m| &m["model_id"]).collect::<Vec<_>>(), [&json!("gpt-6.2-sol")]);
    let renewed = ask("refresh", json!({"account_id": account, "expected_account_revision": 1}));
    assert_eq!(renewed["result"]["session"]["signed_in"], json!(true), "{renewed:#}");
    let ended = ask("sign_out", json!({"account_id": account, "expected_account_revision": 1}));
    assert_eq!((&ended["result"]["session"]["signed_in"], &ended["revocation_unconfirmed"]), (&json!(false), &json!(false)), "{ended:#}");
    // Declined: the app gets a reason that it has words for.
    let flow = ask("start", json!({"account_id": account, "display_name": "ChatGPT"}))["flow"].clone();
    let (callback, state) = read_address(flow["authorization_url"].as_str().unwrap(), &service, &nonce);
    reqwest::blocking::get(format!("{callback}?error=access_denied&state={state}")).unwrap();
    let flow = loop { let flow = ask("status", json!({}))["flow"].clone(); if flow["phase"] != "awaiting_authorization" { break flow; } std::thread::sleep(Duration::from_millis(40)); };
    assert_eq!((&flow["phase"], &flow["error"]), (&json!("failed"), &json!("native_siwc_authorization_declined")));
    assert!(seen.lock().unwrap().iter().all(|(_, headers, body)| !format!("{headers}{body}").to_lowercase().contains("codex")));
    drop(ask); drop(input);
    let _ = bridge.wait();
}
