// SPDX-License-Identifier: AGPL-3.0-only
//! Chats answered by Claude Code and Codex, on a real nola web. The two programs
//! here say what the real ones (2.1 and 0.162) say when their connection breaks,
//! a helper works for them, they need a permission, or they forgot a conversation.
//! Each keeps what it was told in `known-<session>`, one line per turn, and can go back in it.
#![cfg(unix)]
use super::{isolated_conversation_web, ChildGuard};
use serde_json::{json, Value};
use std::io::BufRead;
use std::path::PathBuf;
use std::time::Duration;

const CLAUDE: &str = r#"#!/usr/bin/env python3
import json, os, re, sys, time
if "--version" in sys.argv: print("2.1.358 (Claude Code)"); sys.exit(0)
def option(name): return sys.argv[sys.argv.index(name) + 1] if name in sys.argv else None
def file(session): return os.path.join(os.environ["HOME"], "known-" + session)
resumed, back_to, n = option("--resume"), option("--resume-session-at"), 0
session = resumed if resumed and "--fork-session" not in sys.argv else f"s-{os.getpid()}"
def say(kind, **more): print(json.dumps({"type": kind, "session_id": session, "parent_tool_use_id": None, **more}), flush=True)
def part(text): say("stream_event", event={"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}})
def message(text, helper=None): say("assistant", uuid=f"u-{os.getpid()}-{'h' if helper else 'end'}", parent_tool_use_id=helper, message={"content": [{"type": "text", "text": text}]})
def background(*kinds): say("system", subtype="background_tasks_changed", tasks=[{"task_id": k, "task_type": k} for k in kinds])
def tool(name, helper=None, blocked=None, **args):
    global n; n += 1
    say("assistant", parent_tool_use_id=helper, message={"content": [{"type": "tool_use", "id": f"t{n}", "name": name, "input": args}]})
    say("control_request", request_id=f"r{n}", request={"subtype": "can_use_tool", "tool_name": name, "input": args, "blocked_path": blocked, "tool_use_id": f"t{n}"})
    line = sys.stdin.readline()
    answer = json.loads(line)["response"]["response"] if line else {"behavior": "deny", "message": "Stream closed"}
    told = answer.get("message") or json.dumps(answer["updatedInput"].get("answers", "allowed"))
    say("user", parent_tool_use_id=helper, message={"content": [{"type": "tool_result", "tool_use_id": f"t{n}", "content": told, "is_error": answer["behavior"] == "deny"}]})
def done(text): say("result", is_error=False, result=text)

prompt = json.loads(sys.stdin.readline())["message"]["content"]; task = prompt.splitlines()[-1]
if resumed and not os.path.exists(file(resumed)):
    say("result", subtype="error_during_execution", is_error=True, errors=[f"No conversation found with session ID: {resumed}"]); sys.exit(1)
turns = [json.loads(line) for line in open(file(resumed))] if resumed else []
if back_to: turns = turns[:[turn[0] for turn in turns].index(back_to) + 1]
turns.append([f"u-{os.getpid()}-end", re.findall("KEEP|RED|BLUE|GREEN", prompt)])
with open(file(session), "w") as kept: kept.writelines(json.dumps(turn) + "\n" for turn in turns)
say("system", subtype="init", model="claude")
if task == "break":
    say("stream_event", event={"type": "message_start"}); part("half a sen")
    say("stream_event", event={"type": "message_stop"}, abandoned_blocks={"from_block_index": 0})
    say("system", subtype="api_retry", attempt=1, max_retries=3, retry_delay_ms=500, error_status=529)
    say("stream_event", event={"type": "message_start"}); part("The whole"); part(" sentence."); message("The whole sentence.")
elif task == "helper":
    message("I ask a helper."); background("local_agent"); message("The helper talks.", helper="t9")
    done("I ask a helper."); time.sleep(.6)
    tool("Bash", helper="t9", command="echo late > late.txt"); background(); message("It is done.")
elif task == "outside": tool("Bash", blocked="/etc/nola-e2e", command="echo x > /etc/nola-e2e"); tool("Write", file_path="/etc/nola-e2e", content="x"); message("I could not.")
elif task == "inside": tool("Write", file_path=os.path.join(os.getcwd(), "new.txt"), content="x"); message("Written.")
elif task == "question":
    tool("AskUserQuestion", questions=[{"question": "Which color?", "options": [{"label": "Red", "description": "warm"}, {"label": "Blue", "description": "cold"}]}]); message("Thanks.")
elif task == "recall": message(" ".join(word for turn in turns for word in turn[1]) or "nothing")
else: message("Hello.")
done("The end.")
sys.exit(0 if sys.stdin.read() == "" else 1)
"#;

const CODEX: &str = r#"#!/usr/bin/env python3
import json, os, re, sys
if "--version" in sys.argv: print("codex-cli 0.162.1"); sys.exit(0)
if sys.argv[1] != "app-server": print("the one-shot mode is not for this", file=sys.stderr); sys.exit(1)
asked, policy, thread, turns = 100, None, None, []
def say(**message): print(json.dumps(message), flush=True)
def tell(method, of=None, **params): say(method=method, params={"threadId": of or thread, **params})
def text(id, words, of=None): tell("item/agentMessage/delta", of, itemId=id, delta=words)
def end(of=None): tell("turn/completed", of, turn={"status": "completed"})
def step(kind, status="inProgress", **item): tell("item/started" if status == "inProgress" else "item/completed", item={"id": "i1", "type": kind, "status": status, **item})
def ask(method, **params):
    global asked; asked += 1
    say(id=asked, method=method, params={"threadId": thread, "itemId": "i1", **params})
    return json.loads(sys.stdin.readline())["result"]
def file(session): return os.path.join(os.environ["HOME"], "known-" + session)
old = os.path.exists(os.path.join(os.environ["HOME"], "old-codex"))
for line in sys.stdin:
    message = json.loads(line); method, params = message.get("method"), message.get("params") or {}
    if method == "initialize": say(id=message["id"], result={})
    elif method in ("thread/resume", "thread/fork") and not os.path.exists(file(params["threadId"])): say(id=message["id"], error={"code": -32600, "message": f"no rollout found for thread id {params['threadId']}"})
    elif method in ("thread/start", "thread/resume", "thread/fork"):
        policy, thread = params["approvalPolicy"], params["threadId"] if method == "thread/resume" else f"t-{os.getpid()}"
        turns = [json.loads(line) for line in open(file(params["threadId"]))] if "threadId" in params else []
        # A Codex from before it could go back copies everything and says nothing about it.
        if method == "thread/fork" and not old: turns = turns[:[turn[0] for turn in turns].index(params["lastTurnId"]) + 1]
        say(id=message["id"], result={"thread": {"id": thread, "turns": [{"id": turn[0]} for turn in turns]}, "model": "scripted"})
    elif method == "turn/start":
        prompt = params["input"][0]["text"]; task, turn = prompt.splitlines()[-1], f"turn-{os.getpid()}"; say(id=message["id"], result={"turn": {"id": turn}})
        turns.append([turn, re.findall("KEEP|RED|BLUE|GREEN", prompt)])
        with open(file(thread), "w") as kept: kept.writelines(json.dumps(turn) + "\n" for turn in turns)
        if task == "break":
            text("a", "half a sen"); tell("error", error={"message": "Reconnecting... 1/3"}, willRetry=True); text("b", "The whole sentence.")
        elif task == "helper":
            tell("thread/started", "helper", thread={"id": "helper"}); text("h", "The helper talks.", "helper"); end("helper"); text("a", "It is done.")
        elif task == "change":
            changes = [{"path": os.path.join(os.getcwd(), "kept.txt"), "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-old\n+new\n"}]
            step("fileChange", changes=changes); decision = ask("item/fileChange/requestApproval")["decision"]
            step("fileChange", "completed" if decision == "accept" else "declined", changes=changes); text("a", f"{policy} {decision}")
        elif task == "own tool":
            question = {"mode": "form", "_meta": {"codex_approval_kind": "mcp_tool_call"}, "message": 'Allow the server to run tool "save"?'}
            text("a", " ".join(ask("mcpServer/elicitation/request", serverName=server, **question)["action"] for server in ("nola", "other")))
        elif task == "question":
            text("a", json.dumps(ask("item/tool/requestUserInput", questions=[{"id": "q", "question": "Which color?", "options": [{"label": "Red", "description": "warm"}]}])["answers"]))
        elif task == "recall": text("a", " ".join(word for turn in turns for word in turn[1]) or "nothing")
        else: text("a", "Hello.")
        end()
"#;

struct Chat { http: reqwest::blocking::Client, base: String, home: PathBuf, repo: PathBuf, _web: ChildGuard, _temp: tempfile::TempDir }
/// What a client saw while the reply was written.
struct Reply { text: String, events: Vec<Value> }

impl Reply {
    fn of(&self, kind: &str) -> Vec<&Value> { self.events.iter().filter(|e| e["type"] == kind).collect() }
}

impl Chat {
    fn start() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().canonicalize().unwrap();
        let repo = home.join("repo");
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("kept.txt"), "old\n").unwrap();
        let (web, http, base) = isolated_conversation_web(&home, &home.join("nola.db"), &repo);
        let chat = Self { http, base, home, repo, _web: web, _temp: temp };
        for (name, program) in [("claude_code", CLAUDE), ("codex", CODEX)] {
            let path = chat.home.join(format!("{name}.py"));
            std::fs::write(&path, program).unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            chat.send(reqwest::Method::PUT, &format!("execution-backends/{name}/profile"), json!({"custom_binary_path": path}));
        }
        chat
    }

    fn send(&self, method: reqwest::Method, path: &str, body: Value) -> Value {
        let res = self.http.request(method, format!("{}/api/{path}", self.base)).header("Origin", &self.base).json(&body).send().unwrap();
        let (status, text) = (res.status(), res.text().unwrap());
        assert!(status.is_success(), "{path}: {status} {text}");
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    fn new_chat(&self, profile: &str) -> String {
        let made = self.send(reqwest::Method::POST, "chat/conversations", json!({"title": "E2E", "workspace_root": self.repo}));
        let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned();
        self.send(reqwest::Method::PATCH, &format!("chat/conversations/{id}/runtime-state"), json!({"permission_profile": profile}));
        id
    }

    /// Ask, and answer every request with `decision` and every question with its first option.
    fn ask(&self, id: &str, agent: &str, text: &str, decision: &str) -> Reply {
        let res = self.http.post(format!("{}/api/chat/conversations/{id}/messages", self.base)).header("Origin", &self.base).header("Accept-Language", "zh-CN")
            .timeout(Duration::from_secs(40)).json(&json!({"content": text, "expert_dispatch": "main_agent", "execution_backend": agent})).send().unwrap();
        let mut reply = Reply { text: String::new(), events: Vec::new() };
        for line in std::io::BufReader::new(res).lines() {
            let line = line.unwrap();
            let Some(event) = line.strip_prefix("data: ").and_then(|data| serde_json::from_str::<Value>(data).ok()) else { continue };
            match event["type"].as_str().unwrap_or_default() {
                "text_delta" => reply.text.push_str(event["delta"].as_str().unwrap()),
                "stream_reset" => reply.text.clear(),
                "permission_requested" => { self.send(reqwest::Method::POST, &format!("chat/conversations/{id}/permission"), json!({"request_id": event["request_id"], "decision": decision})); }
                "user_question" => { self.send(reqwest::Method::POST, &format!("chat/conversations/{id}/user-input"), json!({"request_id": event["request_id"], "answer": event["options"][0]})); }
                _ => {}
            }
            reply.events.push(event);
        }
        assert!(reply.of("error").is_empty(), "{agent} {text}: {:#?}", reply.events);
        let kept = self.send(reqwest::Method::GET, &format!("chat/conversations/{id}/messages"), Value::Null);
        assert_eq!(kept["messages"].as_array().unwrap().last().unwrap()["content"], json!(reply.text), "{agent} {text}: the reply changed after it was written");
        reply
    }
}

#[test]
fn real_agent_replies_survive_broken_connections_helpers_and_lost_conversations() {
    let chat = Chat::start();
    for (agent, helped, notice) in [
        ("claude_code", "I ask a helper.\n\nIt is done.", "0.5 s 后重试 (1/3) · Claude Code (HTTP 529)"),
        ("codex", "It is done.", "正在重新连接 (1/3) · Codex"),
    ] {
        let id = chat.new_chat("workspace_auto");
        // What was written before the break is written again. It must not stay there twice.
        let broken = chat.ask(&id, agent, "break", "deny");
        assert_eq!(broken.text, "The whole sentence.");
        assert_eq!(broken.of("status_notice").iter().map(|e| e["message"].as_str().unwrap()).collect::<Vec<_>>(), [notice]);
        // A helper ends its own turn first, speaks to the agent only, and may still need a permission.
        let reply = chat.ask(&id, agent, "helper", "deny");
        assert_eq!(reply.text, helped);
        assert!(reply.of("tool_finished").iter().all(|e| e["is_error"] == false), "{:#?}", reply.events);
        // Agents delete old conversations. The chat goes on in a new one.
        for file in std::fs::read_dir(&chat.home).unwrap().flatten().filter(|f| f.file_name().to_string_lossy().starts_with("known-")) {
            std::fs::remove_file(file.path()).unwrap();
        }
        for _ in 0..2 { assert_eq!(chat.ask(&id, agent, "hello", "deny").text, "Hello."); }
    }
}

#[test]
fn real_agents_ask_the_person_by_the_rules_of_nola() {
    let chat = Chat::start();
    let asked = |reply: &Reply| reply.of("permission_requested").iter().map(|e| e["tool"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    let told = |reply: &Reply| reply.of("tool_finished").iter().map(|e| (e["is_error"].as_bool().unwrap(), e["summary"].as_str().unwrap().to_owned())).collect::<Vec<_>>();

    let auto = chat.new_chat("workspace_auto");
    // In its folder the agent works without a question. Beyond it, a command is asked about and a file is refused.
    let inside = chat.ask(&auto, "claude_code", "inside", "deny");
    assert_eq!((asked(&inside), told(&inside)[0].0), (vec![], false), "{:#?}", inside.events);
    let outside = chat.ask(&auto, "claude_code", "outside", "deny");
    assert_eq!(asked(&outside), ["bash"]);
    let refused = told(&outside);
    assert!(refused[0].0 && refused[0].1.contains("did NOT run") && refused[1].0 && refused[1].1.contains("escapes workspace"), "{refused:?}");
    let allowed = chat.ask(&auto, "claude_code", "outside", "allow_once");
    assert!(!told(&allowed)[0].0, "{:#?}", allowed.events);
    // Its questions reach the person.
    assert_eq!(told(&chat.ask(&auto, "claude_code", "question", "deny")), [(false, r#"{"Which color?": "Red"}"#.to_owned())]);
    assert_eq!(chat.ask(&auto, "codex", "question", "deny").text, r#"{"q": {"answers": ["Red"]}}"#);
    // Nola checks its own tools itself. Those of others are asked about.
    let tools = chat.ask(&auto, "codex", "own tool", "deny");
    assert_eq!((tools.text.as_str(), asked(&tools)), ("accept decline", vec!["mcp__other__save".to_owned()]));

    let cautious = chat.new_chat("cautious");
    for (decision, words) in [("deny", "untrusted decline"), ("allow_once", "untrusted accept")] {
        let change = chat.ask(&cautious, "codex", "change", decision);
        assert_eq!((change.text.as_str(), asked(&change)), (words, vec!["apply_patch".to_owned()]));
        let request = change.of("permission_requested")[0];
        assert!(request["target_preview"].as_str().unwrap().contains("kept.txt") && request["arguments"].to_string().contains("+new"), "{request:#}");
    }
}

/// What the person took back must be gone for the agent too, and what they kept must reach it once.
#[test]
fn real_agents_go_back_with_an_edited_or_branched_chat() {
    let chat = Chat::start();
    let post = |id: &str, path: &str, body: Value| chat.send(reqwest::Method::POST, &format!("chat/conversations/{id}/{path}"), body);
    let messages = |id: &str| chat.send(reqwest::Method::GET, &format!("chat/conversations/{id}/messages"), Value::Null)["messages"].as_array().unwrap().clone();
    let take_back = |id: &str| {
        let question = messages(id).into_iter().rfind(|m| m["role"] == "user").unwrap();
        post(id, "truncate", json!({"message_id": question["id"]}));
    };
    let branch = |id: &str, body: Value| {
        let made = post(id, "branch", body);
        made["conversation_id"].as_str().or_else(|| made["id"].as_str()).or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned()
    };
    for (agent, old) in [("claude_code", false), ("codex", false), ("codex", true)] {
        if old { std::fs::write(chat.home.join("old-codex"), "").unwrap(); }
        let say = |id: &str, words: &str| chat.ask(id, agent, words, "deny").text;
        let recall = |id: &str, known: &str, when: &str| {
            assert_eq!(say(id, "recall"), known, "{agent} (old: {old}) {when}");
            take_back(id);
        };
        let id = chat.new_chat("workspace_auto");
        for word in ["KEEP", "RED"] { say(&id, word); }
        take_back(&id);
        say(&id, "BLUE");
        recall(&id, "KEEP BLUE", "after an edit");
        let first = messages(&id).into_iter().find(|m| m["role"] == "assistant").unwrap();
        let copy = branch(&id, json!({"message_id": first["id"]}));
        say(&copy, "GREEN");
        recall(&copy, "KEEP GREEN", "in a branch");
        recall(&id, "KEEP BLUE", "in the chat that was branched");
        let whole = branch(&id, json!({}));
        recall(&whole, "KEEP BLUE", "in a branch of everything");
        for _ in 0..2 { take_back(&id); }
        assert_eq!(say(&id, "recall"), "nothing", "{agent} (old: {old}) after everything was taken back");
    }
}
