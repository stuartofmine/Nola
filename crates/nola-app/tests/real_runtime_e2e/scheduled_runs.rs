// SPDX-License-Identifier: AGPL-3.0-only
//! A scheduled task does the same whether its time has come or a person presses "Run now" in a real nola web.
use super::shared_state::App;
use reqwest::Method;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Writes `out.txt` when it is asked for a file, and keeps everything it was sent.
fn writing_model() -> (String, Arc<Mutex<Vec<Value>>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|rows| rows.last()).cloned().unwrap_or_default();
        let (delta, end) = if last["role"] == "user" && last["content"].to_string().contains("Write the file") {
            (json!({"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "write_file", "arguments": "{\"path\":\"out.txt\",\"content\":\"done\"}"}}]}), "tool_calls")
        } else if last["content"].to_string().contains("Break") {
            kept.lock().unwrap().push(body);
            let _ = request.respond(tiny_http::Response::from_string("{\"error\":{\"message\":\"no such model\"}}").with_status_code(404));
            continue;
        } else {
            (json!({"content": "The letter is ready."}), "stop")
        };
        kept.lock().unwrap().push(body);
        let _ = request.respond(tiny_http::Response::from_string(format!(
            "data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}),
        )).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    (address, seen)
}

#[test]
fn real_task_runs_the_same_by_time_and_by_hand_e2e() {
    let app = App::new();
    let (address, seen) = writing_model();
    app.models_at(&address, [64_000, 64_000]);
    let workspace = &app.suite.workspace_root;
    std::fs::write(workspace.join("AGENTS.md"), "House rule: mention the lantern.").unwrap();

    let define = |name: &str, prompt: &str, more: Value| -> String {
        let mut input = json!({"name": name, "format": "agent", "prompt": prompt, "frequency": "custom_cron", "cron": "* * * * *", "enabled": true,
            "workspaceRoot": workspace, "approvedCapabilities": ["files"],
            "executionSpec": {"kind": "agent", "spec": {"prompt": prompt, "permission_profile": "workspace_auto"}}});
        input.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let id = app.web(Method::POST, "/api/scheduled-actions", input.clone())["action"]["id"].as_str().unwrap().to_owned();
        let approve = if input["format"] == "script" { "approve-script" } else { "authorize" };
        app.web(Method::POST, &format!("/api/scheduled-actions/{id}/{approve}"), json!({"approvedCapabilities": input["approvedCapabilities"], "confirmSafety": true}));
        id
    };
    let run = |id: &str, body: Value| app.web(Method::POST, &format!("/api/scheduled-actions/{id}/run-now"), body);
    let list = || app.web(Method::GET, "/api/scheduled-actions", Value::Null)["actions"].clone();
    let action = |id: &str| list().as_array().unwrap().iter().find(|a| a["id"] == id).cloned().unwrap();
    let asked = |text: &str| seen.lock().unwrap().iter().filter(|body| body["messages"].to_string().contains(text)).cloned().collect::<Vec<_>>();
    let chat = |id: &Value| app.web(Method::GET, &format!("/api/chat/conversations/{}/messages", id.as_str().unwrap()), Value::Null);
    let says = |chat: &Value, text: &str| chat["messages"].as_array().unwrap_or_else(|| panic!("{chat}")).iter()
        .filter(|row| row["content"].as_str().is_some_and(|said| said.contains(text))).count();

    // By its time.
    let timer = define("Letter", "Write the letter", json!({}));
    app.web(Method::POST, "/api/automations/tick", json!({}));
    let until = Instant::now() + Duration::from_secs(20);
    while action(&timer)["latestResult"].is_null() {
        assert!(Instant::now() < until, "{}", action(&timer));
        std::thread::sleep(Duration::from_millis(50));
    }
    let by_time = asked("Write the letter");
    assert_eq!(by_time.len(), 1);
    let first = chat(&action(&timer)["latestResult"]["conversationId"]);
    app.web(Method::DELETE, &format!("/api/scheduled-actions/{timer}"), json!({}));

    // By hand, also while the task is paused. The model gets the same rules, tools and work.
    seen.lock().unwrap().clear();
    let hand = define("Letter", "Write the letter", json!({"enabled": false}));
    let answer = run(&hand, json!({"occurrenceKey": "one"}));
    assert_eq!(answer["receipt"]["terminal"]["result"]["value"]["kind"], "answered", "{answer}");
    let by_hand = asked("Write the letter");
    assert_eq!(by_hand.len(), 1);
    assert_eq!(by_time[0]["tools"], by_hand[0]["tools"]);
    assert_eq!(by_time[0]["messages"], by_hand[0]["messages"]);
    assert!(by_hand[0]["messages"].to_string().contains("mention the lantern"), "{}", by_hand[0]["messages"]);

    // The same request again, as after a lost connection, finds the run instead of starting one more.
    let again = run(&hand, json!({"occurrenceKey": "one"}));
    assert_eq!((&again["result"]["resultId"], &again["receipt"]), (&answer["result"]["resultId"], &answer["receipt"]));
    assert_eq!(asked("Write the letter").len(), 1);
    assert_eq!(action(&hand)["enabled"], false);

    // Both chats show the request and the answer once.
    for chat in [&first, &chat(&answer["result"]["conversationId"])] {
        assert_eq!((says(chat, "Write the letter"), says(chat, "The letter is ready.")), (1, 1), "{chat}");
    }

    // The permissions chosen for the task count for both. What needs a person is told as such.
    let free = define("Notes", "Write the file", json!({}));
    assert_eq!(run(&free, json!({}))["receipt"]["terminal"]["result"]["value"]["kind"], "answered");
    assert_eq!(std::fs::read_to_string(workspace.join("out.txt")).unwrap(), "done");
    std::fs::write(workspace.join("out.txt"), "kept").unwrap();
    let careful = define("Notes", "Write the file", json!({"approvedCapabilities": [],
        "executionSpec": {"kind": "agent", "spec": {"prompt": "Write the file", "permission_profile": "cautious"}}}));
    let blocked = run(&careful, json!({}));
    assert_eq!(action(&careful)["latestResult"]["status"], "blocked", "{}", action(&careful));
    assert_eq!(blocked["receipt"]["terminal"]["result"]["value"]["kind"], "blocked", "{blocked}");
    assert!(blocked["ok"] == false && std::fs::read_to_string(workspace.join("out.txt")).unwrap() == "kept");

    // A failure has a chat too, and the answer leads there.
    let broken = define("Broken", "Break", json!({}));
    let failed = run(&broken, json!({}));
    assert_eq!(failed["receipt"]["terminal"]["result"]["value"]["kind"], "failed", "{failed}");
    assert!(failed["error"].as_str().is_some_and(|text| text.contains("no such model")), "{failed}");
    // The list of what needs the person names it once, until its notice is read.
    let rows = || app.web(Method::POST, "/api/activity", json!({"locale": "en"}))["entries"].as_array().unwrap().iter()
        .filter(|row| row["conversation_id"] == failed["result"]["conversationId"]).cloned().collect::<Vec<_>>();
    assert!(rows().len() == 1 && rows()[0]["section"] == "attention" && rows()[0]["status_text"] == "Failed", "{:#?}", rows());
    app.native("notifications_mark_read", json!({"id": rows()[0]["notification_id"]}));
    assert!(rows().len() == 1 && rows()[0]["section"] == "outcome", "{:#?}", rows());
    let why = chat(&failed["result"]["conversationId"]);
    assert!(says(&why, "Break") == 1 && why["messages"].to_string().contains("no such model"), "{why}");

    // A script needs no model, and its output stands in the chat.
    let script = define("Count", "", json!({"format": "script", "script": "echo seven", "approvedCapabilities": ["shell"], "executionSpec": null}));
    let counted = run(&script, json!({}));
    assert_eq!(counted["receipt"]["terminal"]["result"]["value"]["kind"], "action_completed", "{counted}");
    let chat = chat(&counted["result"]["conversationId"]);
    assert_eq!(says(&chat, "seven"), 1, "{chat}");

    // A task for a later moment keeps its moment.
    let later = define("Once", "Write the letter", json!({"oneShot": true, "runAtMs": nola_types::now_ms() + 3_600_000}));
    run(&later, json!({}));
    assert_eq!(action(&later)["enabled"], true);
}
