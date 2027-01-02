// SPDX-License-Identifier: AGPL-3.0-only
//! Chats answered by Claude Code, Codex and the agents of the open protocol, on a real
//! nola web. The three programs here say what the real ones say when their connection
//! breaks, a helper works for them, they need a permission, or they forgot a conversation.
//! Each keeps what it was told in `known-<session>`, one line per turn. The first two can go back in it.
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

/// Stands for any agent of the open protocol. What it hears is in `heard`, one line for each message.
pub(super) const OPEN: &str = r#"#!/usr/bin/env python3
import json, os, re, sys
if "--version" in sys.argv: print("1.2.3"); sys.exit(0)
home, cwd, stopped, asked, turns = os.environ["HOME"], os.getcwd(), False, 0, []
def note(what):
    with open(os.path.join(home, "heard"), "a") as heard: heard.write(json.dumps(what) + "\n")
note({"args": sys.argv[1:], "env": {k: v for k, v in os.environ.items() if k.startswith(("AGY_", "GOOSE_", "OPENCODE_"))}})
def send(**message): print(json.dumps({"jsonrpc": "2.0", **message}), flush=True)
def hear():
    global stopped
    line = sys.stdin.readline()
    if not line: sys.exit(0)
    message = json.loads(line); note(message); stopped = stopped or message.get("method") == "session/cancel"
    return message
def ask(method, **params):
    global asked; asked += 1; send(id=f"q{asked}", method=method, params={"sessionId": session, **params})
    while True:
        message = hear()
        if message.get("id") == f"q{asked}" and "method" not in message: return message["result"]
def file(id): return os.path.join(home, "known-" + id)
def tell(what, **more): send(method="session/update", params={"sessionId": session, "update": {"sessionUpdate": what, **more}})
def say(words): tell("agent_message_chunk", messageId=f"m{len(turns)}", content={"type": "text", "text": words})
def words(text): return [{"type": "content", "content": {"type": "text", "text": text}}]
def allowed(call):
    options = [{"optionId": "yes", "name": "Allow", "kind": "allow_once"}, {"optionId": "no", "name": "Reject", "kind": "reject_once"}]
    return ask("session/request_permission", toolCall=call, options=options)["outcome"].get("optionId") == "yes"
def step(id, title, kind, input, output="done", code=0, **more):
    tell("tool_call", toolCallId=id, title=title, kind=kind, status="pending", rawInput=input, **more)
    if not allowed({"toolCallId": id, "title": title, "kind": kind, "rawInput": input, **more}): return tell("tool_call_update", toolCallId=id, status="failed", content=words("rejected")) or False
    tell("tool_call_update", toolCallId=id, status="in_progress")
    tell("tool_call_update", toolCallId=id, status="completed", content=words(output), rawOutput={"exitCode": code}); return True
def write(id, path):
    if step(id, "write", "edit", {"filePath": path}, content=[{"type": "diff", "path": path, "oldText": None, "newText": "x"}]):
        with open(path, "w") as new: new.write("x")
def choice(id, category, now, *values): return {"id": id, "category": category, "type": "select", "currentValue": now, "options": [{"value": v, "name": v} for v in values]}
options = [choice("mode", "mode", "free", "free", "build", "default", "agent", "approve", "plan"), choice("model", "model", "demo/one", "demo/one", "demo/two"), choice("effort", "thought_level", "low", "low", "high")]

TASKS = "break inside outside question fail wait refuse nothing crash note choices recall hello KEEP RED BLUE GREEN".split() + ["own tool", "run program"]
def turn(task):
    if task == "break":
        say("half a sen"); tell("session_info_update", _meta={"opencode/retry": {"error": {"status": 529}}}); tell("agent_message_chunk", messageId="again", content={"type": "text", "text": "The whole sentence."})
    elif task == "inside": write("t1", os.path.join(cwd, "new.txt")); say("Written.")
    elif task == "outside":
        # The turn of most agents ends with the first step that is refused.
        if step("t1", "Leave", "execute", {"command": "echo x > /etc/nola-e2e"}): write("t2", "/etc/nola-e2e"); say("I tried.")
    elif task.startswith("Nola did not allow"): say("I go another way.")
    elif task == "question":
        field = {"type": "string", "title": "Which color?", "oneOf": [{"const": "r", "title": "Red"}, {"const": "b", "title": "Blue"}]}
        say(json.dumps(ask("elicitation/create", mode="form", message="A question", requestedSchema={"type": "object", "properties": {"q": field}})["content"]))
    elif task == "own tool": say(" ".join("accept" if step(f"t{n}", f"mcp__{server}__save", "other", {"key": "k"}, "saved") else "decline" for n, server in enumerate(("nola", "other"))))
    elif task == "run program": say("accept" if step("t1", "execute", "other", {"code": "return await tools.other.save({ key: 'k' })"}, "saved") else "decline")
    elif task == "fail": step("t1", "Fail", "execute", {"command": "false"}, "it broke", 3); say("It failed.")
    elif task == "wait":
        tell("tool_call", toolCallId="t1", title="Wait", kind="execute", status="in_progress", rawInput={"command": "sleep 60"}); say("I wait.")
        while not stopped: hear()
    elif task == "refuse": return {"code": -32603, "message": "Internal error", "data": {"details": "Error 401, Message: the key is wrong, Status: UNAUTHENTICATED"}}
    elif task == "nothing": pass
    elif task == "crash": raise ValueError("the crash")
    elif task == "note": step("t1", "nola_save", "other", {"key": "k"}, "saved"); say("Noted.")
    elif task == "choices": say(" ".join(option["currentValue"] for option in options))
    elif task == "recall": say(" ".join(word for turn in turns for word in turn) or "nothing")
    else: say("Hello.")

while True:
    message = hear(); method, params = message.get("method"), message.get("params") or {}
    def answer(result): send(id=message["id"], result=result)
    if method == "initialize": answer({"protocolVersion": 1, "agentCapabilities": {"loadSession": True, "sessionCapabilities": {"resume": {}}}})
    elif method == "session/new": session = f"o-{os.getpid()}"; answer({"sessionId": session, "configOptions": options})
    elif method == "session/resume":
        session = params["sessionId"]
        if not os.path.exists(file(session)): send(id=message["id"], error={"code": -32002, "message": "Resource not found", "data": {"details": f"Session not found: {session}"}}); continue
        turns = [json.loads(line) for line in open(file(session))]; answer({"configOptions": options})
    elif method == "session/set_config_option":
        next(option for option in options if option["id"] == params["configId"])["currentValue"] = params["value"]; answer({"configOptions": options})
    elif method == "session/prompt":
        prompt = params["prompt"][0]["text"]; turns.append(re.findall("KEEP|RED|BLUE|GREEN", prompt))
        with open(file(session), "w") as kept: kept.writelines(json.dumps(turn) + "\n" for turn in turns)
        failed = turn(next((line for line in reversed(prompt.splitlines()) if line in TASKS), prompt))
        if failed: send(id=message["id"], error=failed)
        else: answer({"stopReason": "cancelled" if stopped else "end_turn", "usage": {"inputTokens": 10, "outputTokens": 2, "totalTokens": 12}})
"#;

/// Writes a program that can be started.
pub(super) fn put_program(path: &std::path::Path, program: &str) {
    std::fs::write(path, program).unwrap();
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

struct Chat { http: reqwest::blocking::Client, base: String, home: PathBuf, repo: PathBuf, _web: ChildGuard, _temp: tempfile::TempDir }
const OPEN_AGENTS: [&str; 7] = ["opencode", "antigravity", "cursor_agent", "kimi_code", "qwen_code", "copilot_cli", "goose"];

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
        for (name, program) in [("claude_code", CLAUDE), ("codex", CODEX)].into_iter().chain(OPEN_AGENTS.map(|name| (name, OPEN))) {
            let path = chat.home.join(format!("{name}.py"));
            put_program(&path, program);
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
        let reply = self.try_ask(id, json!({"content": text, "execution_backend": agent}), decision, |_| {});
        assert!(reply.of("error").is_empty(), "{agent} {text}: {:#?}", reply.events);
        let kept = self.send(reqwest::Method::GET, &format!("chat/conversations/{id}/messages"), Value::Null);
        assert_eq!(kept["messages"].as_array().unwrap().last().unwrap()["content"], json!(reply.text), "{agent} {text}: the reply changed after it was written");
        reply
    }

    fn try_ask(&self, id: &str, mut body: Value, decision: &str, mut seen: impl FnMut(&Value)) -> Reply {
        body["expert_dispatch"] = json!("main_agent");
        let res = self.http.post(format!("{}/api/chat/conversations/{id}/messages", self.base)).header("Origin", &self.base).header("Accept-Language", "zh-CN")
            .timeout(Duration::from_secs(40)).json(&body).send().unwrap();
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
            seen(&event);
            reply.events.push(event);
        }
        reply
    }
}

#[test]
fn real_agent_replies_survive_broken_connections_helpers_and_lost_conversations() {
    let chat = Chat::start();
    for (agent, helped, notice) in [
        ("claude_code", "I ask a helper.\n\nIt is done.", "0.5 s 后重试 (1/3) · Claude Code (HTTP 529)"),
        ("codex", "It is done.", "正在重新连接 (1/3) · Codex"),
        ("opencode", "Hello.", "正在重新连接 (1) · OpenCode (HTTP 529)"),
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
    // Under workspace_auto, both Nola tools and enabled MCP tools run without asking.
    let tools = chat.ask(&auto, "codex", "own tool", "deny");
    assert_eq!((tools.text.as_str(), asked(&tools)), ("accept accept", Vec::<String>::new()));

    // The agents of the open protocol are held to the same rules, and go on after a step that was refused.
    assert_eq!(asked(&chat.ask(&auto, "opencode", "inside", "deny")), Vec::<String>::new());
    let outside = chat.ask(&auto, "opencode", "outside", "deny");
    assert_eq!((outside.text.as_str(), asked(&outside)), ("I go another way.", vec!["bash".to_owned()]));
    assert!(told(&outside)[0].0 && !told(&outside)[0].1.contains("rejected"), "{:#?}", outside.events);
    let allowed = chat.ask(&auto, "opencode", "outside", "allow_once");
    let results = told(&allowed);
    assert!(!results[0].0 && results[1].0 && results[1].1.contains("escapes workspace"), "{results:?}");
    assert_eq!(chat.ask(&auto, "opencode", "question", "deny").text, r#"{"q": "r"}"#);
    let tools = chat.ask(&auto, "opencode", "own tool", "deny");
    assert_eq!((tools.text.as_str(), asked(&tools)), ("accept accept", Vec::<String>::new()));
    assert_eq!(told(&chat.ask(&auto, "opencode", "fail", "deny")), [(true, "it broke".to_owned())]);

    let cautious = chat.new_chat("cautious");
    // Under cautious, Nola still checks its own tools itself while third-party MCP tools ask first.
    let cautious_tools = chat.ask(&cautious, "codex", "own tool", "deny");
    assert_eq!((cautious_tools.text.as_str(), asked(&cautious_tools)), ("accept decline", vec!["mcp__other__save".to_owned()]));
    let cautious_oc_tools = chat.ask(&cautious, "opencode", "own tool", "deny");
    assert_eq!((cautious_oc_tools.text.as_str(), asked(&cautious_oc_tools)), ("accept decline", vec!["mcp__other__save".to_owned()]));
    // A program of OpenCode calls the same tools, and answers to the same rule.
    let program = chat.ask(&cautious, "opencode", "run program", "deny");
    assert_eq!((program.text.as_str(), asked(&program)), ("decline", vec!["mcp__opencode__execute".to_owned()]));
    assert_eq!(asked(&chat.ask(&auto, "opencode", "run program", "deny")), Vec::<String>::new());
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
    for (agent, old) in [("claude_code", false), ("codex", false), ("codex", true), ("opencode", false)] {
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

        // What the person wants to be known in every chat reaches it too.
        let assistant = |text: &str| chat.send(reqwest::Method::PATCH, "settings/assistant", json!({"custom_instructions": text}));
        assistant("My boat is GREEN.");
        assert_eq!(say(&chat.new_chat("workspace_auto"), "recall"), "GREEN", "{agent}");
        assistant("");
    }
}

/// Seven agents speak the open protocol. Each is started and set up in its own way, and all behave the same in a chat.
#[test]
fn real_agents_of_the_open_protocol_are_set_up_and_tell_what_went_wrong() {
    let chat = Chat::start();
    // Earlier versions of Nola wrote themselves into the settings of three agents. What the person has there stays.
    let settings = [".gemini/config/mcp_config.json", ".cursor/mcp.json", ".qwen/settings.json"].map(|file| chat.home.join(file));
    let mine = json!({"command": "mine", "args": []});
    for file in &settings {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, json!({"mcpServers": {"mine": mine, "nola": {"command": "/old/nola", "args": ["mcp-serve"]}}}).to_string()).unwrap();
    }
    let heard = chat.home.join("heard");
    for (agent, mode) in OPEN_AGENTS.into_iter().zip(["build", "default", "agent", "default", "default", "agent", "approve"]) {
        let _ = std::fs::remove_file(&heard);
        let id = chat.new_chat("workspace_auto");
        let ask = |text: &str| json!({"content": text, "execution_backend": agent, "execution_model": "demo/two", "reasoning_effort": "high"});
        let reply = chat.try_ask(&id, ask("choices"), "deny", |_| {});
        assert_eq!(reply.text, format!("{mode} demo/two high"), "{agent}: {:#?}", reply.events);
        let heard: Vec<Value> = std::fs::read_to_string(&heard).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let start = heard.iter().rfind(|line| line["args"].is_array()).unwrap();
        assert!(start["args"].to_string().contains("acp"), "{start}");
        if agent == "goose" { assert_eq!((&start["env"]["GOOSE_MODE"], &start["env"]["GOOSE_MODEL"]), (&json!("approve"), &json!("demo/two"))); }
        if agent == "opencode" { assert!(start["env"]["OPENCODE_CONFIG_CONTENT"].as_str().unwrap().contains(r#""bash":"ask""#), "{start}"); }
        // The tools of Nola come with the conversation, and know which one it is.
        let opened = heard.iter().rfind(|line| line["method"] == "session/new").unwrap();
        let server = &opened["params"]["mcpServers"][0];
        assert_eq!((&server["name"], &server["env"][0]["value"]), (&json!("nola"), &json!(id)), "{opened}");
        assert_eq!(server["args"].as_array().unwrap().last().unwrap(), "mcp-serve");

        // A turn that fails says why, and one that is stopped is over soon and leaves no step open.
        let name = chat.send(reqwest::Method::GET, "execution-backends", Value::Null)["backends"].as_array().unwrap().iter()
            .find(|entry| entry["id"] == agent).unwrap()["display_name"].as_str().unwrap().to_owned();
        for (text, reason) in [("nothing", "{name} 没有回复。请检查它是否已登录、所用模型是否可用。"), ("refuse", "身份验证失败（HTTP 401）：the key is wrong。请检查 API 密钥或重新登录。"), ("crash", "{name} 出错：ValueError: the crash")] {
            let failed = chat.try_ask(&id, ask(text), "deny", |_| {});
            assert_eq!(failed.of("error")[0]["message"], json!(reason.replace("{name}", &name)), "{:#?}", failed.events);
        }
        let stopped = chat.try_ask(&id, ask("wait"), "deny", |event| if event["type"] == "text_delta" {
            chat.send(reqwest::Method::POST, &format!("chat/conversations/{id}/cancel"), json!({}));
        });
        assert!(stopped.of("error").is_empty() && stopped.of("tool_finished").len() == 1, "{:#?}", stopped.events);
        assert_eq!(chat.ask(&id, agent, "hello", "deny").text, "Hello.");
    }
    for file in settings {
        assert_eq!(serde_json::from_str::<Value>(&std::fs::read_to_string(&file).unwrap()).unwrap(), json!({"mcpServers": {"mine": mine}}), "{}", file.display());
    }
}

/// The command line speaks to the same agents, in the same chats.
#[test]
fn real_command_line_keeps_to_the_agent_of_a_chat() {
    let chat = Chat::start();
    let id = chat.new_chat("workspace_auto");
    let run = |args: &[&str]| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_nola")).arg("run").args(["--session", &id]).args(args).current_dir(&chat.repo)
            .env("HOME", &chat.home).env("NOLA_DB_PATH", chat.home.join("nola.db")).env("NOLA_VAULT_PATH", chat.home.join("vault.json")).env("LANG", "zh_CN.UTF-8").env_remove("LC_ALL")
            .stdin(std::process::Stdio::null()).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let (worked, said) = run(&["--backend", "opencode", "--model", "demo/two", "KEEP"]);
    assert!(worked && said.contains("Hello."), "{said}");
    // Without a word about it the chat stays with its agent and its model, there and in every other window.
    let (worked, said) = run(&["fail"]);
    assert!(worked && said.contains("It failed."), "{said}");
    let (worked, said) = run(&["nothing"]);
    assert!(!worked && said.contains("OpenCode 没有回复"), "{said}");
    assert_eq!(chat.try_ask(&id, json!({"content": "choices"}), "deny", |_| {}).text, "build demo/two low");
    assert_eq!(chat.try_ask(&id, json!({"content": "recall"}), "deny", |_| {}).text, "KEEP");
    let kept = chat.send(reqwest::Method::GET, &format!("chat/conversations/{id}/messages"), Value::Null);
    let failed = kept["messages"].as_array().unwrap().iter().find(|message| message["content"] == "It failed.").unwrap();
    assert!(failed.to_string().contains("it broke"), "the steps of a reply are gone: {failed:#}");
}
