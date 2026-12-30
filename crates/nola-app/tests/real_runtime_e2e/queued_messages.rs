// SPDX-License-Identifier: AGPL-3.0-only
//! Messages that wait for the end of a reply are sent by the host: a real nola web and a scripted model
//! service, and no client that would send them. What goes on, what stands still and why is read from Core.
use super::{isolated_conversation_web, ChildGuard};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A model that echoes. It keeps a text with `hold` back until the test lets it go.
fn model(allowed: Arc<Mutex<HashSet<String>>>) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let allowed = allowed.clone();
        std::thread::spawn(move || {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let body: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let last = body["messages"].as_array().and_then(|all| all.last()).cloned().unwrap_or(Value::Null);
            // After a stopped reply its question and the next one arrive as one message.
            let text = last["content"].as_str().unwrap_or_default().split("<runtime_reminder").next().unwrap_or_default()
                .trim().lines().last().unwrap_or_default().to_owned();
            if text.contains("broken") {
                let answer = tiny_http::Response::from_string(json!({"error": {"message": "No.", "code": "invalid_api_key"}}).to_string());
                let _ = request.respond(answer.with_status_code(401));
                return;
            }
            let deadline = Instant::now() + Duration::from_secs(40);
            while text.contains("hold") && Instant::now() < deadline && !allowed.lock().unwrap().iter().any(|word| text.contains(word.as_str())) {
                std::thread::sleep(Duration::from_millis(10));
            }
            let order = text.split_once("RUN ").filter(|_| last["role"] == "user").map(|(_, args)| args.to_owned());
            let (delta, reason) = match order {
                Some(args) => (json!({"tool_calls": [{"index": 0, "id": nola_types::new_id(), "type": "function", "function": {"name": "bash", "arguments": args}}]}), "tool_calls"),
                None => (json!({"content": format!("re: {text}")}), "stop"),
            };
            let answer = format!("data: {}\n\ndata: [DONE]\n\n", json!({"id": "x", "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}));
            let _ = request.respond(tiny_http::Response::from_string(answer).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
        });
    });
    endpoint
}

struct Host { http: reqwest::blocking::Client, base: String, repo: PathBuf, allowed: Arc<Mutex<HashSet<String>>>, process: ChildGuard }

impl Host {
    fn start(home: &Path, allowed: Arc<Mutex<HashSet<String>>>) -> Self {
        let repo = home.join("repo");
        let _ = std::fs::create_dir(&repo);
        let (process, http, base) = isolated_conversation_web(home, &home.join("nola.db"), &repo);
        Self { http, base, repo, allowed, process }
    }

    fn send(&self, method: &str, path: &str, body: Value) -> Value {
        let res = self.http.request(method.parse().unwrap(), format!("{}/api/{path}", self.base)).header("Origin", &self.base)
            .header("Accept-Language", "zh-CN").json(&body).send().unwrap();
        let (status, text) = (res.status(), res.text().unwrap());
        assert!(status.is_success(), "{path}: {status} {text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    fn chat(&self) -> Chat<'_> { self.chat_in(&self.repo) }

    fn chat_in(&self, folder: &Path) -> Chat<'_> {
        let made = self.send("POST", "chat/conversations", json!({"title": "E2E", "workspace_root": folder}));
        Chat { host: self, id: made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned() }
    }

    fn allow(&self, word: &str) { self.allowed.lock().unwrap().insert(word.to_owned()); }
}

struct Chat<'a> { host: &'a Host, id: String }

impl Chat<'_> {
    fn send(&self, method: &str, path: &str, body: Value) -> Value {
        self.host.send(method, &format!("chat/conversations/{}/{path}", self.id), body)
    }

    /// Starts a reply and leaves, like a page that is closed.
    fn ask(&self, text: &str) -> String {
        let url = format!("{}/api/chat/conversations/{}/messages", self.host.base, self.id);
        let res = self.host.http.post(url).header("Origin", &self.host.base)
            .json(&json!({"content": text, "keep_running_on_disconnect": true, "expert_dispatch": "main_agent"})).send().unwrap();
        assert!(res.status().is_success(), "{}", res.status());
        let run = res.headers()["X-Nola-Run-Id"].to_str().unwrap().to_owned();
        self.wait("the reply runs", |snap| snap["active_run_id"] == run.as_str());
        run
    }

    fn queue(&self, text: &str) -> String {
        self.send("POST", "queue", json!({"content": text, "host_send": true}))["item"]["id"].as_str().unwrap().to_owned()
    }

    fn snapshot(&self) -> Value { self.send("GET", "runtime-snapshot", Value::Null) }

    fn wait(&self, what: &str, done: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let snap = self.snapshot();
            if done(&snap) { return snap; }
            assert!(Instant::now() < deadline, "{what}: {snap:#}\n{:#?}", self.said());
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// The conversation as every client shows it.
    fn said(&self) -> Vec<String> {
        self.send("GET", "messages", Value::Null)["messages"].as_array().unwrap().iter()
            .map(|m| m["content"].as_str().unwrap_or_default().to_owned()).collect()
    }

    /// Waits until everything rests with these messages left, and none of them goes later.
    fn rests_with(&self, texts: &[&str]) -> Value {
        let rests = |snap: &Value| !matches!(snap["phase"].as_str(), Some("running" | "waiting_interaction" | "cancelling"))
            && waiting(snap) == texts && snap["queued_messages"].as_array().unwrap().iter().all(|item| item["host_send"].is_null());
        self.wait("the queue rests", rests);
        std::thread::sleep(Duration::from_millis(900));
        let snap = self.snapshot();
        assert!(rests(&snap), "{snap:#}");
        snap
    }
}

fn waiting(snap: &Value) -> Vec<&str> {
    snap["queued_messages"].as_array().unwrap().iter().map(|item| item["content"].as_str().unwrap()).collect()
}

#[test]
fn real_queued_messages_go_on_without_a_client_and_stand_still_when_they_should() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let allowed: Arc<Mutex<HashSet<String>>> = Arc::default();
    let mut host = Host::start(&home, allowed.clone());
    host.send("POST", "models/config", json!({"connection_id": "m", "endpoint": model(allowed.clone()), "protocol": "chat_completions", "model": "scripted", "api_key": "x"}));

    // One after another, in order, with nobody connected.
    let chat = host.chat();
    chat.ask("hold one");
    for text in ["two", "three", "four"] { chat.queue(text); }
    assert_eq!(waiting(&chat.snapshot()), ["two", "three", "four"]);
    host.allow("hold one");
    chat.rests_with(&[]);
    assert_eq!(chat.said(), ["hold one", "re: hold one", "two", "re: two", "three", "re: three", "four", "re: four"]);
    // A message that comes too late to wait for anything goes at once.
    chat.queue("five");
    chat.rests_with(&[]);
    assert_eq!(chat.said()[8..], ["five", "re: five"]);

    // Stop holds everything. "Send now" sends the chosen one and leaves the rest.
    let chat = host.chat();
    chat.ask("hold forever");
    let first = chat.queue("later");
    let second = chat.queue("now");
    chat.send("POST", "cancel", json!({}));
    chat.rests_with(&["later", "now"]);
    chat.send("POST", &format!("queue/{second}/steer"), json!({"expected_run_id": "", "host_send": true}));
    chat.wait("the chosen message is answered", |snap| waiting(snap) == ["later"] && snap["phase"] == "idle");
    chat.rests_with(&["later"]);
    assert_eq!(chat.said().last().unwrap(), "re: now");
    chat.send("DELETE", &format!("queue/{first}"), Value::Null);

    // An interruption sends the message that it was made for, and only that one.
    let run = chat.ask("hold on");
    let _ = chat.queue("rest");
    let urgent = chat.queue("urgent");
    chat.send("POST", &format!("queue/{urgent}/steer"), json!({"expected_run_id": run, "host_send": true}));
    chat.rests_with(&["rest"]);
    assert_eq!(chat.said().last().unwrap(), "re: urgent");

    // Nothing goes on after a failed reply.
    let chat = host.chat();
    chat.ask("hold broken");
    chat.rests_with(&[]);
    let chat = host.chat();
    chat.ask("hold for a while");
    chat.queue("broken");
    chat.queue("not after this");
    host.allow("for a while");
    chat.rests_with(&["not after this"]);

    // Another device sends its own message. Those behind it wait, and go once it is out of the way.
    let chat = host.chat();
    chat.ask("hold for the phone");
    let phone = chat.send("POST", "queue", json!({"content": "from the phone"}))["item"]["id"].as_str().unwrap().to_owned();
    chat.queue("after the phone");
    host.allow("for the phone");
    chat.wait("the reply ends", |snap| snap["phase"] == "idle");
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(waiting(&chat.snapshot()), ["from the phone", "after the phone"]);
    chat.send("DELETE", &format!("queue/{phone}"), Value::Null);
    chat.rests_with(&[]);
    assert_eq!(chat.said().last().unwrap(), "re: after the phone");

    // A device that takes the conversation over does not stop what was already left to the host.
    let chat = host.chat();
    chat.ask("hold for the handoff");
    chat.queue("goes on");
    let handoff = |action: &str| {
        let res = host.http.post(format!("{}/api/chat/conversations/{}/handoff", host.base, chat.id)).header("Origin", &host.base)
            .header("X-Nola-Handoff-Key", "0123456789abcdef0123456789abcdef").json(&json!({"action": action})).send().unwrap();
        assert!(res.status().is_success(), "{}", res.text().unwrap());
    };
    handoff("acquire");
    host.allow("for the handoff");
    chat.rests_with(&[]);
    handoff("release");
    assert_eq!(chat.said().last().unwrap(), "re: goes on");

    // Without a reader, an approval still waits for a person instead of being refused.
    #[cfg(unix)]
    {
        let chat = host.chat();
        chat.send("PATCH", "runtime-state", json!({"permission_profile": "cautious"}));
        chat.ask("hold for the command");
        chat.queue(r#"RUN {"command":"echo made > made.txt"}"#);
        host.allow("for the command");
        let snap = chat.wait("the command asks", |snap| snap["pending_interactions"].as_array().is_some_and(|all| !all.is_empty()));
        assert!(snap["pending_interactions"][0]["title"].as_str().is_some_and(|t| t.chars().any(|c| c > '\u{2fff}')), "in the language of the person: {snap:#}");
        chat.send("POST", "permission", json!({"request_id": snap["pending_interactions"][0]["request_id"], "decision": "allow_once"}));
        chat.rests_with(&[]);
        assert_eq!(std::fs::read_to_string(host.repo.join("made.txt")).unwrap().trim(), "made");
    }

    // A reply of another process ends without telling the host. The next message follows it.
    let chat = host.chat();
    let mut terminal = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["run", "hold in the terminal", "--session", &chat.id]).current_dir(&host.repo)
        .env("NOLA_DB_PATH", home.join("nola.db")).env("NOLA_VAULT_PATH", home.join("vault.json")).env("HOME", &home)
        .env("NOLA_PROJECT_ROOT", &host.repo).env("NOLA_CLI_PROJECT_ROOT", &host.repo)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while chat.said().is_empty() {
        assert!(Instant::now() < deadline, "the terminal did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    chat.queue("after the terminal");
    std::thread::sleep(Duration::from_millis(1200));
    assert_eq!(waiting(&chat.snapshot()), ["after the terminal"]);
    host.allow("in the terminal");
    assert!(terminal.wait().unwrap().success());
    chat.rests_with(&[]);
    assert_eq!(chat.said(), ["hold in the terminal", "re: hold in the terminal", "after the terminal", "re: after the terminal"]);

    // A phone can choose an agent only for itself. The host sends the message with that one.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let agent = home.join("agent");
        std::fs::write(&agent, concat!("#!/bin/sh\ncase \"$*\" in *--version*) echo '2.0.0 (Claude Code)'; exit 0;; esac\nread -r line\n",
            "echo '{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\"}'\necho '{\"type\":\"result\",\"result\":\"from the agent\"}'\n")).unwrap();
        std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
        host.send("PUT", "execution-backends/claude_code/profile", json!({"custom_binary_path": agent}));
        let chat = host.chat();
        chat.ask("hold for the agent");
        chat.send("POST", "queue", json!({"content": "with my agent", "host_send": true, "execution_backend": "claude_code"}));
        host.allow("for the agent");
        chat.rests_with(&[]);
        assert_eq!(chat.said(), ["hold for the agent", "re: hold for the agent", "with my agent", "from the agent"]);
    }

    // A second host on the same data, such as the Mac app, does not stop what the first one sends.
    let chat = host.chat();
    chat.ask("hold for the second host");
    chat.queue("with two hosts");
    let second = Host::start(&home, allowed.clone());
    std::thread::sleep(Duration::from_millis(700));
    host.allow("for the second host");
    chat.rests_with(&[]);
    assert_eq!(chat.said(), ["hold for the second host", "re: hold for the second host", "with two hosts", "re: with two hosts"]);
    drop(second);

    // A host that was killed leaves the messages, but sends nothing by itself when it is back.
    let chat = host.chat();
    chat.ask("hold until the end");
    chat.queue("after the restart");
    let id = chat.id.clone();
    let _ = host.process.0.kill();
    let _ = host.process.0.wait();
    drop(host);
    host = Host::start(&home, allowed);
    let chat = Chat { host: &host, id };
    chat.rests_with(&["after the restart"]);

    // Nor without its folder. It says why, and goes when the person asks again.
    let folder = host.repo.join("moved");
    std::fs::create_dir(&folder).unwrap();
    let chat = host.chat_in(&folder);
    chat.ask("hold for the folder");
    let id = chat.queue("needs the folder");
    std::fs::remove_dir(&folder).unwrap();
    host.allow("for the folder");
    let snap = chat.rests_with(&["needs the folder"]);
    let error = &snap["queued_messages"][0]["error"];
    assert!(error["user_message"].as_str().is_some_and(|text| text.contains("文件夹")), "{error:#}");
    std::fs::create_dir(&folder).unwrap();
    chat.send("POST", &format!("queue/{id}/steer"), json!({"expected_run_id": "", "host_send": true}));
    chat.rests_with(&[]);
    assert_eq!(chat.said().last().unwrap(), "re: needs the folder");
}
