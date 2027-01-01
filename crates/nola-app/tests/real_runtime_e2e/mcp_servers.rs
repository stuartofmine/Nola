// SPDX-License-Identifier: AGPL-3.0-only
//! MCP servers as people meet them: one that wants a sign-in and takes it back, and
//! one that is slow, asks back and breaks. Real host, terminal, processes and HTTP.
use super::{isolated_conversation_web, ChildGuard};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What the service with accounts knows: the tokens that count, and who asked for what.
#[derive(Default)]
struct Accounts { made: usize, good: Option<String>, renewals_stop: bool, renewed: usize, scopes: Vec<String> }

/// An MCP server behind accounts. The address of the sign-in is only in its refusal.
fn service() -> (String, Arc<Mutex<Accounts>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", server.server_addr());
    let accounts = Arc::new(Mutex::new(Accounts::default()));
    let (known, here) = (Arc::clone(&accounts), base.clone());
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let mut body = String::new();
        let _ = request.as_reader().read_to_string(&mut body);
        let bearer = request.headers().iter().find(|h| h.field.equiv("authorization")).map(|h| h.value.as_str().trim_start_matches("Bearer ").to_owned());
        let url = reqwest::Url::parse(&format!("{here}{}", request.url())).unwrap();
        let mut known = known.lock().unwrap();
        let mut header = None;
        let issue = |known: &mut Accounts| {
            known.made += 1;
            known.good = Some(format!("token-{}", known.made));
            (200, json!({"access_token": known.good, "refresh_token": "renew", "token_type": "Bearer", "expires_in": 3600}))
        };
        let (status, answer) = match url.path() {
            "/tools" if bearer.is_none() || bearer != known.good => {
                header = Some(format!("WWW-Authenticate: Bearer error=\"invalid_token\", resource_metadata=\"{here}/about\", scope=\"notes:read\""));
                (401, json!({}))
            }
            "/tools" => {
                let ask: Value = serde_json::from_str(&body).unwrap_or_default();
                let result = match ask["method"].as_str().unwrap_or("") {
                    "initialize" => json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "notes", "version": "1"}}),
                    "tools/list" => json!({"tools": [{"name": "find_note", "description": "Finds a note", "inputSchema": {"type": "object"}}]}),
                    _ => json!({}),
                };
                if ask["id"].is_null() { (202, json!({})) } else { (200, json!({"jsonrpc": "2.0", "id": ask["id"], "result": result})) }
            }
            "/about" => (200, json!({"resource": format!("{here}/tools"), "authorization_servers": [format!("{here}/people")]})),
            "/.well-known/openid-configuration/people" => (200, json!({"issuer": format!("{here}/people"), "authorization_endpoint": format!("{here}/agree"),
                "token_endpoint": format!("{here}/token"), "registration_endpoint": format!("{here}/register"), "code_challenge_methods_supported": ["S256"]})),
            "/register" => (201, json!({"client_id": "nola-e2e"})),
            "/agree" => {
                let value = |name: &str| url.query_pairs().find(|(key, _)| key == name).map(|(_, value)| value.into_owned()).unwrap_or_default();
                known.scopes.push(value("scope"));
                header = Some(format!("Location: {}?code=yes&state={}", value("redirect_uri"), value("state")));
                (302, json!({}))
            }
            "/token" if body.contains("grant_type=refresh_token") && known.renewals_stop => (400, json!({"error": "invalid_grant"})),
            "/token" => { known.renewed += usize::from(body.contains("grant_type=refresh_token")); issue(&mut known) }
            _ => (404, json!({})),
        };
        let mut reply = tiny_http::Response::from_string(answer.to_string()).with_status_code(status).with_header("Content-Type: application/json".parse::<tiny_http::Header>().unwrap());
        if let Some(header) = header { reply = reply.with_header(header.parse::<tiny_http::Header>().unwrap()); }
        let _ = request.respond(reply);
    });
    (base, accounts)
}

fn nola(home: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nola"));
    command.args(args).current_dir(home.join("ws")).env("HOME", home).env("NOLA_DB_PATH", home.join("nola.db")).env("NOLA_VAULT_PATH", home.join("vault.json"))
        .env("NOLA_PROJECT_ROOT", home.join("ws")).env("NOLA_CLI_PROJECT_ROOT", home.join("ws")).stdin(Stdio::null());
    command
}

fn until<T>(what: &str, mut look: impl FnMut() -> Result<T, String>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match look() {
            Ok(found) => return found,
            Err(seen) => assert!(Instant::now() < deadline, "{what}: {seen}"),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn mcp_sign_in_is_offered_kept_and_taken_back_on_every_surface_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir(home.join("ws")).unwrap();
    let (_host, http, base) = isolated_conversation_web(&home, &home.join("nola.db"), &home.join("ws"));
    let (service, accounts) = service();
    let call = |method: &str, path: &str, language: &str, body: Value| -> (u16, Value) {
        let answer = http.request(method.parse().unwrap(), format!("{base}{path}")).header("Origin", &base).header("Accept-Language", language)
            .timeout(Duration::from_secs(60)).json(&body).send().unwrap();
        (answer.status().as_u16(), answer.json().unwrap_or_default())
    };
    let shown = || call("GET", "/api/mcp", "en", Value::Null).1["servers"].as_array().unwrap().iter().find(|s| s["id"] == "notes").cloned().unwrap_or_default();
    let in_state = |state: &str| until(state, || { let now = shown(); if now["availability"] == state { Ok(now) } else { Err(now.to_string()) } });

    // Added in the web, looked at by the host without a chat. Reading the list is no news for anyone.
    assert_eq!(call("POST", "/api/mcp", "en", json!({"id": "notes", "name": "Notes", "transport": "http", "url": format!("{service}/tools")})).0, 200);
    in_state("authorization_required");
    let cursor = call("GET", "/api/changes", "en", Value::Null).1["cursor"].as_str().unwrap().replace('~', "%7E");
    shown();
    let quiet = call("GET", &format!("/api/changes?cursor={cursor}&wait_ms=2500"), "en", Value::Null).1;
    assert!(quiet["topics"].as_array().is_none_or(|topics| topics.iter().all(|topic| topic != "capabilities")), "{quiet}");

    // The browser agrees and comes back to this computer.
    let (status, started) = call("POST", "/api/mcp/notes/sign-in", "en", json!({}));
    assert_eq!(status, 200, "{started}");
    let page = reqwest::blocking::get(started["address"].as_str().unwrap()).unwrap();
    assert_eq!(page.status(), 200);
    assert!(page.text().unwrap().contains("nola:signin-complete"));
    let ready = in_state("available");
    assert_eq!((&ready["protocol_version"], &ready["tools"]["find_note"]["description"]), (&json!("2025-06-18"), &json!("Finds a note")), "{ready}");
    assert_eq!(accounts.lock().unwrap().scopes, ["notes:read"], "the refusal named the scope");
    let news = call("GET", &format!("/api/changes?cursor={cursor}&wait_ms=5000"), "en", Value::Null).1;
    assert!(news["topics"].as_array().unwrap().iter().any(|topic| topic == "capabilities"), "{news}");

    // The service forgets the token before its time. One renewal, and nobody notices.
    accounts.lock().unwrap().good = None;
    assert_eq!(call("POST", "/api/mcp/notes/check", "en", json!({})).1["server"]["availability"], "available");
    assert_eq!(accounts.lock().unwrap().renewed, 1);

    // It refuses the renewal as well. The terminal says how to go on, and a program gets a failure.
    { let mut now = accounts.lock().unwrap(); now.good = None; now.renewals_stop = true; }
    let checked = nola(&home, &["mcp", "check", "notes"]).output().unwrap();
    assert_eq!(checked.status.code(), Some(1));
    assert_eq!(serde_json::from_slice::<Value>(&checked.stdout).unwrap()["state"], "needs sign-in");
    in_state("authorization_required");
    let doctor: Value = serde_json::from_slice(&nola(&home, &["doctor"]).output().unwrap().stdout).unwrap();
    assert!(doctor["checks"].as_array().unwrap().iter().any(|row| row["name"] == "mcp" && row["state"] == "warn"), "{doctor}");

    // Signed in again in the terminal. The running host knows at once.
    let mut login = ChildGuard(nola(&home, &["mcp", "login", "notes"]).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let address = BufReader::new(login.0.stderr.take().unwrap()).lines().map_while(Result::ok).find_map(|line| line.trim().starts_with("http").then(|| line.trim().to_owned())).unwrap();
    assert_eq!(reqwest::blocking::get(address).unwrap().status(), 200);
    assert!(login.0.wait().unwrap().success());
    in_state("available");

    // Signed out, the token is gone. Removed, nothing of it stays.
    assert_eq!(call("POST", "/api/mcp/notes/sign-out", "en", json!({})).1["server"]["availability"], "authorization_required");
    for (path, language, status, reason) in [
        ("/api/mcp/nobody/check", "zh-CN", 404, "未找到 MCP 服务 'nobody'。"),
        ("/api/mcp/nobody/check", "de", 404, "MCP-Server 'nobody' nicht gefunden."),
    ] {
        let (got, answer) = call("POST", path, language, json!({}));
        assert_eq!((got, answer["message"].as_str().or(answer["error"].as_str())), (status, Some(reason)), "{answer}");
    }
    assert_eq!(call("DELETE", "/api/mcp/notes", "en", Value::Null).1["deleted"], true);
    assert_eq!(call("POST", "/api/mcp", "en", json!({"id": "notes", "name": "Notes", "transport": "http", "url": format!("{service}/tools")})).0, 409);
    // A phone or another computer cannot open the browser here.
    let far = http.post(format!("{base}/api/mcp/notes/sign-in")).header("Origin", &base).header("Host", "nola.example").json(&json!({})).send().unwrap();
    assert!(far.status().is_client_error());
}

/// A phone and the Mac app run Core inside themselves, one command after the other. No command waits for a server.
#[test]
fn an_app_signs_in_to_an_mcp_server_without_blocking_its_commands_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("app.db").display().to_string();
    let (service, _accounts) = service();
    let app = unsafe { nola_app::ffi::nola_core_application_open(path.as_ptr(), path.len()) };
    assert!(!app.is_null());
    let ask = |command: Value| -> Value {
        let (body, start) = (json!({"protocol_version": 1, "request_id": nola_types::new_id(), "client_id": "e2e", "command": {"type": "mcp", "arguments": {"command": command}}}).to_string(), Instant::now());
        let raw = unsafe { nola_app::ffi::nola_core_application_submit(app, body.as_ptr(), body.len()) };
        let answer = serde_json::from_str(unsafe { std::ffi::CStr::from_ptr(raw) }.to_str().unwrap()).unwrap();
        unsafe { nola_app::ffi::nola_core_free_c_string(raw) };
        assert!(start.elapsed() < Duration::from_secs(2), "{body} took {:?}", start.elapsed());
        answer
    };
    let result = |command: Value| { let answer = ask(command); let found = answer.pointer("/result/result").unwrap_or(&answer["result"]).clone(); assert!(!found.is_null(), "{answer}"); found };
    let in_state = |state: &str| until(state, || { let now = result(json!({"type": "get", "id": "notes"})); if now["availability"] == state { Ok(now) } else { Err(now.to_string()) } });

    result(json!({"type": "create", "id": "notes", "display_name": "Notes", "enabled": true, "configuration_json": json!({"url": format!("{service}/tools")}).to_string()}));
    let before = in_state("authorization_required");
    let mut started = result(json!({"type": "sign_in", "id": "notes"}));
    until("the address", || {
        if started["address"].is_null() { started = result(json!({"type": "sign_in_address", "id": "notes"})); }
        if started["address"].is_null() { Err(started.to_string()) } else { Ok(()) }
    });
    assert_eq!(reqwest::blocking::get(started["address"].as_str().unwrap()).unwrap().status(), 200);
    let ready = in_state("available");
    assert_eq!((&ready["signed_in"], ready["revision"] == before["revision"]), (&json!(true), true), "a contact is no edit: {ready}");

    // Every check ends with a new time, also without a difference.
    let first = until("the time", || { let now = result(json!({"type": "get", "id": "notes"})); now["checked_at_ms"].as_i64().ok_or(now.to_string()) });
    result(json!({"type": "check", "id": "notes"}));
    until("a newer time", || { let now = result(json!({"type": "get", "id": "notes"})); if now["checked_at_ms"].as_i64() > Some(first) { Ok(()) } else { Err(now.to_string()) } });
    assert_eq!(result(json!({"type": "sign_out", "id": "notes"}))["availability"], "authorization_required");
    assert!(ask(json!({"type": "sign_in", "id": "nobody"})).to_string().contains("not found"));
    unsafe { nola_app::ffi::nola_core_application_free(app) };
}

/// Slow to start, asks the client whether it lives before it answers, and breaks on request.
const SLOW: &str = r#"#!/usr/bin/env python3
import json, os, sys, time
folder = sys.argv[1]
if os.path.exists(os.path.join(folder, "broken")): print("Error: NOTES_KEY is not set", file=sys.stderr); sys.exit(3)
with open(os.path.join(folder, "started"), "a") as log: log.write(f"{os.getpid()}\n")
time.sleep(1.5)
def say(message): print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)
for line in sys.stdin:
    ask = json.loads(line)
    if "id" not in ask: continue
    method = ask["method"]
    if method == "tools/call":
        say({"id": "are-you-there", "method": "ping"})
        alive = json.loads(sys.stdin.readline())
        result = {"content": [{"type": "text", "text": "note " + ask["params"]["arguments"]["word"] + (" alive" if alive.get("result") == {} else " " + json.dumps(alive))}]}
    elif method == "initialize": result = {"protocolVersion": "2025-06-18", "capabilities": {"tools": {}}, "serverInfo": {"name": "slow", "version": "1"}}
    elif method == "tools/list": result = {"tools": [{"name": "note", "description": "Reads a note", "inputSchema": {"type": "object", "properties": {"word": {"type": "string"}}}}]}
    else: result = {}
    say({"id": ask["id"], "result": result})
"#;

#[cfg(unix)]
#[test]
fn a_slow_mcp_server_serves_chats_at_the_same_time_and_says_why_it_broke_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    std::fs::create_dir(home.join("ws")).unwrap();
    let program = home.join("slow.py");
    std::fs::write(&program, SLOW).unwrap();

    // The model looks for the tool and takes it when it is offered.
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let models = format!("http://{}/v1", server.server_addr());
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let mut body = String::new();
        let _ = request.as_reader().read_to_string(&mut body);
        let body: Value = serde_json::from_str(&body).unwrap_or_default();
        let tool = body["tools"].as_array().into_iter().flatten().filter_map(|tool| tool["function"]["name"].as_str()).find(|name| name == &"mcp_slow_note");
        let answers: Vec<String> = body["messages"].as_array().into_iter().flatten().filter(|message| message["role"] == "tool").map(|message| message["content"].to_string()).collect();
        let take = |name: &str, arguments: &str| (json!({"tool_calls": [{"index": 0, "id": nola_types::new_id(), "type": "function", "function": {"name": name, "arguments": arguments}}]}), "tool_calls");
        let (delta, reason) = match (answers.len(), tool) {
            (0, _) => take("tool_search", "{\"query\":\"reads a note\"}"),
            (1, Some(name)) => take(name, "{\"word\":\"blue\"}"),
            _ => (json!({"content": format!("got {}", answers.last().unwrap())}), "stop"),
        };
        let reply = format!("data: {}\n\ndata: [DONE]\n\n", json!({"id": "x", "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}));
        let _ = request.respond(tiny_http::Response::from_string(reply).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });

    let (_host, http, base) = isolated_conversation_web(&home, &home.join("nola.db"), &home.join("ws"));
    let call = |method: &str, path: &str, body: Value| -> String {
        let answer = http.request(method.parse().unwrap(), format!("{base}{path}")).header("Origin", &base).timeout(Duration::from_secs(60)).json(&body).send().unwrap();
        let (status, text) = (answer.status(), answer.text().unwrap());
        assert!(status.is_success(), "{method} {path}: {status} {text}");
        text
    };
    call("POST", "/api/models/config", json!({"connection_id": "m", "endpoint": models, "protocol": "chat_completions", "model": "scripted", "api_key": "x"}));
    let add = |id: &str| call("POST", "/api/mcp", json!({"id": id, "name": id, "transport": "stdio", "command": "python3", "args": [program, home]}));
    let chat = || {
        let made: Value = serde_json::from_str(&call("POST", "/api/chat/conversations", json!({"title": "notes", "workspace_root": home.join("ws")}))).unwrap();
        let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned();
        call("POST", &format!("/api/chat/conversations/{id}/messages"), json!({"content": "read the blue note", "expert_dispatch": "main_agent", "execution_mode": "auto"}))
    };
    let shown = |id: &str| serde_json::from_str::<Value>(&call("GET", "/api/mcp", Value::Null)).unwrap()["servers"].as_array().unwrap().iter().find(|s| s["id"] == id).cloned().unwrap_or_default();

    // Two chats begin while the server still starts. Both get its tool, from one process.
    add("slow");
    let replies: Vec<String> = std::thread::scope(|scope| {
        let chats = [scope.spawn(&chat), scope.spawn(&chat)];
        chats.into_iter().map(|one| one.join().unwrap()).collect()
    });
    for reply in &replies { assert!(reply.contains("note blue alive"), "{reply}"); }
    let started = || std::fs::read_to_string(home.join("started")).unwrap().lines().map(|pid| pid.parse::<i32>().unwrap()).collect::<Vec<_>>();
    let pids = started();
    assert_eq!(pids.len(), 1, "{pids:?}");
    let alive = |pid: i32| unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive(pids[0]));

    // Work that nobody attends gets it as far as its permissions go: a scheduled task when that was approved for it,
    // work handed to Nola itself, and a goal once the person always allows this server.
    let post = |path: &str, body: Value| serde_json::from_str::<Value>(&call("POST", path, body)).unwrap();
    let task = |name: &str, types: Value| {
        let made = post("/api/scheduled-actions", json!({"name": name, "format": "agent", "prompt": "read the blue note", "frequency": "daily", "time": "09:00",
            "enabled": true, "approvedCapabilities": types}));
        let id = made["action"]["id"].as_str().unwrap();
        post(&format!("/api/scheduled-actions/{id}/authorize"), json!({"approvedCapabilities": types}));
        post(&format!("/api/scheduled-actions/{id}/run-now"), json!({})).to_string()
    };
    assert!(task("with notes", json!(["mcp"])).contains("note blue alive"));
    let without = task("without", json!(["files"]));
    assert!(!without.contains("mcp_slow_note"), "{without}");
    let run = post("/api/orchestration/runs", json!({"title": "E2E", "workspace_root": home.join("ws"), "items": [{"id": "own", "title": "own", "backend": "nola", "prompt": "read the blue note"}]}));
    let id = run["run"]["id"].as_str().unwrap();
    until("dispatched work", || {
        let now = call("GET", &format!("/api/orchestration/runs/{id}"), Value::Null);
        if now.contains("note blue alive") { Ok(()) } else { Err(now) }
    });
    let goal = |objective: &str| {
        let made = post("/api/goals", json!({"id": objective, "objective": objective, "title": objective, "status": "pending", "workspace_root": home.join("ws")}));
        post(&format!("/api/goals/{}/run", made["id"].as_str().unwrap()), json!({})).to_string()
    };
    let cautious = goal("cautious");
    assert!(!cautious.contains("note blue"), "{cautious}");
    post("/api/agent/permission_rules", json!([{"tool_pattern": "mcp_slow_*", "action": "allow"}]));
    let allowed = goal("allowed");
    assert!(allowed.contains("note blue alive"), "{allowed}");
    assert_eq!(started(), pids, "every kind of work shares the one connection");

    // Removed in the terminal. The host closes the process without a restart.
    assert!(nola(&home, &["mcp", "remove", "slow"]).output().unwrap().status.success());
    until("the process of a removed server", || if alive(pids[0]) { Err("still runs".into()) } else { Ok(()) });

    // What a server writes before it dies is the reason that people see.
    std::fs::write(home.join("broken"), "").unwrap();
    add("other");
    let failed = until("unavailable", || { let now = shown("other"); if now["availability"] == "unavailable" { Ok(now) } else { Err(now.to_string()) } });
    assert!(failed["error"].as_str().unwrap().contains("NOTES_KEY is not set"), "{failed}");
    std::fs::remove_file(home.join("broken")).unwrap();
    call("POST", "/api/mcp/other/check", json!({}));
    assert_eq!(shown("other")["availability"], "available", "{}", shown("other"));
}
