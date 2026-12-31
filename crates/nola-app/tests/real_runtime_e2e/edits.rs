// SPDX-License-Identifier: AGPL-3.0-only
//! Editing a question on a device. The old turns leave in the write that starts the new one, so
//! an edit that never starts costs nothing, and one that did start is never sent twice.
use nola_app::core_agent_turn::CoreAgentTurnPump;
use nola_store::Store;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

struct Device { store: Store, suite: std::sync::Arc<nola_modules::ModulesSuite>, _root: tempfile::TempDir }

impl Device {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let work = root.path().canonicalize().unwrap();
        let store = Store::open(&work.join("chat.db")).unwrap();
        let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(store.clone(), work, None));
        Self { store, suite, _root: root }
    }
    fn core(&self, command: &str, args: Value) -> Result<Value, (&'static str, String)> {
        nola_app::daemon::dispatch_command(&self.store, &self.suite, command, &args)
    }
    fn start(&self, run: &str, prompt: &str) -> CoreAgentTurnPump {
        CoreAgentTurnPump::start(self.store.clone(), self.suite.clone(), self.suite.workspace_root.clone(), &json!({
            "conversation_id": "chat", "run_id": run, "route": {"mode": "local_host", "model": "device"},
            "prompt": prompt, "permission_profile": "cautious",
        })).unwrap()
    }
    /// Why this turn may not start. The model hears nothing of it.
    fn refused(&self, run: &str, prompt: &str) -> String {
        let (turn, deadline) = (self.start(run, prompt), Instant::now() + Duration::from_secs(20));
        loop {
            assert!(Instant::now() < deadline, "{run} stalled");
            let event = turn.poll(100);
            match event["kind"].as_str().unwrap() {
                "turn_failed" => return event.to_string(),
                "local_model_request" | "turn_completed" | "eof" => panic!("{event}"),
                _ => {}
            }
        }
    }
    /// One whole turn. Returns what the model was given.
    fn ask(&self, run: &str, prompt: &str) -> String {
        let turn = self.start(run, prompt);
        let (mut given, deadline) = (String::new(), Instant::now() + Duration::from_secs(20));
        loop {
            assert!(Instant::now() < deadline, "{run} stalled");
            let event = turn.poll(100);
            match event["kind"].as_str().unwrap() {
                "local_model_request" => {
                    given = event["messages"].to_string();
                    assert_eq!(turn.respond(&json!({"request_id": event["request_id"], "kind": "completed", "content": format!("Reply to {prompt}")}))["ok"], true);
                }
                "turn_completed" => return given,
                "turn_failed" | "eof" => panic!("{event}"),
                _ => {}
            }
        }
    }
    fn edit(&self, run: &str, message: &str, text: &str) -> Value {
        self.core("prepare_in_place_resend", json!({"input": {
            "operation_id": run, "conversation_id": "chat", "message_id": message, "edited_text": text,
        }})).unwrap()
    }
    fn shown(&self) -> Vec<String> {
        let loaded = self.core("load_conversation", json!({"conversation_id": "chat"})).unwrap();
        loaded["messages"].as_array().unwrap_or_else(|| panic!("{loaded}")).iter()
            .map(|row| row["parts"][0]["content_text"].as_str().unwrap_or_else(|| panic!("{row}")).to_owned()).collect()
    }
    fn started(&self, run: &str) -> bool { !self.core("load_run_identity", json!({"run_id": run})).unwrap().is_null() }
    fn title(&self) -> String { self.store.get_session("chat").unwrap().unwrap().title }
}

#[test]
fn real_device_edit_replaces_turns_only_when_it_starts_e2e() {
    let device = Device::new();
    device.ask("one", "Plan the Lisbon trip");
    device.ask("two", "And the hotel?");
    let whole = ["Plan the Lisbon trip", "Reply to Plan the Lisbon trip", "And the hotel?", "Reply to And the hotel?"];
    assert_eq!(device.shown(), whole);
    assert_eq!(device.title(), "Plan the Lisbon trip");

    // Prepared, and then the app is closed: nothing happened.
    let prepared = device.edit("edit", "one:user", "Plan the Porto trip");
    assert_eq!((&prepared["run_id"], &prepared["user_message_id"], &prepared["replacement"]), (&json!("edit"), &json!("edit:user"), &Value::Null));
    assert_eq!(device.shown(), whole);
    assert!(!device.started("edit"));
    assert_eq!(device.edit("edit", "one:user", "Plan the Porto trip")["run_id"], "edit");

    // A newer question makes that edit old. It is refused, and asking again works.
    device.ask("three", "And a museum?");
    let refused = device.refused("edit", "Plan the Porto trip");
    assert!(refused.contains("revision_conflict"), "{refused}");
    assert_eq!(device.shown().len(), 6);
    assert!(!device.started("edit"));

    device.edit("edit-2", "one:user", "Plan the Porto trip");
    let given = device.ask("edit-2", "Plan the Porto trip");
    assert!(given.contains("Porto") && !given.contains("Lisbon") && !given.contains("museum"), "{given}");
    let edited = ["Plan the Porto trip", "Reply to Plan the Porto trip"];
    assert_eq!(device.shown(), edited);
    assert!(device.started("edit-2"));
    // The question that named the chat is gone, so the new one names it.
    assert_eq!(device.title(), "Plan the Porto trip");

    // The answer got lost and the client sends the same edit once more.
    let refused = device.refused("edit-2", "Plan the Porto trip");
    assert!(refused.contains("already sent"), "{refused}");
    assert_eq!(device.shown(), edited);

    // A name the person gave stays.
    device.core("rename_conversation", json!({"conversation_id": "chat", "title": "Holiday"})).unwrap();
    device.edit("edit-3", "edit-2:user", "Plan the Braga trip");
    device.ask("edit-3", "Plan the Braga trip");
    assert_eq!((device.title().as_str(), device.shown()[0].as_str()), ("Holiday", "Plan the Braga trip"));

    // With the chat go the texts of its edits.
    device.edit("edit-4", "edit-3:user", "Never sent");
    device.core("delete_conversation", json!({"conversation_id": "chat"})).unwrap();
    for prefix in ["prepared_in_place_resend", "run_identity:"] {
        assert!(device.store.list_kv_prefix(prefix).unwrap().is_empty(), "{prefix}");
    }
}

/// The page of a browser and the process that the Mac starts for a turn edit the same chat.
#[test]
fn real_web_and_worker_edits_share_one_rule_e2e() {
    use super::shared_state::{curious_model, App};
    use reqwest::Method;
    use std::io::Write;
    let app = App::new();
    let (address, seen) = curious_model();
    app.models_at(&address, [64_000, 64_000]);
    let chat = app.web(Method::POST, "/api/chat/conversations", json!({}))["conversationId"].as_str().unwrap().to_owned();
    let post = |body: Value| {
        seen.lock().unwrap().clear();
        let reply = app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
            .header("Accept", "text/event-stream").json(&body).send().unwrap();
        (reply.status().as_u16(), reply.text().unwrap())
    };
    let questions = || app.web(Method::GET, &format!("/api/chat/conversations/{chat}/messages"), Value::Null)["messages"].as_array().unwrap().iter()
        .filter(|row| row["role"] == "user").map(|row| (row["id"].as_str().unwrap().to_owned(), row["seq"].as_i64().unwrap(), row["content"].as_str().unwrap().to_owned()))
        .collect::<Vec<_>>();
    let title = || app.store.get_session(&chat).unwrap().unwrap().title;
    let given = || json!(*seen.lock().unwrap()).to_string();

    assert_eq!(post(json!({"content": "Plan the Lisbon trip", "stream": true})).0, 200);
    assert_eq!(post(json!({"content": "And the hotel?", "stream": true})).0, 200);
    assert_eq!((title().as_str(), questions().len()), ("Plan the Lisbon trip", 2));

    // The Mac edits the first question. Its worker runs the turn in a process of its own.
    let prepared = app.native("prepare_in_place_resend", json!({"input": {
        "operation_id": "from-the-mac", "conversation_id": chat, "message_id": questions()[0].0, "edited_text": "Plan the Porto trip",
    }}));
    assert_eq!(questions().len(), 2);
    seen.lock().unwrap().clear();
    let mut worker = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["run", "--json", "--host-request-stdin", "--session", &chat, "--db"]).arg(app._root.path().canonicalize().unwrap().join("chat.db"))
        .env("HOME", app._root.path()).current_dir(&app.suite.workspace_root)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    writeln!(worker.stdin.take().unwrap(), "{}", json!({
        "prompt": "Plan the Porto trip", "submission_id": prepared["run_id"], "user_message_id": prepared["user_message_id"],
        "assistant_message_id": "from-the-mac:assistant", "connection_id": "shared", "model_id": "model-a",
    })).unwrap();
    let output = worker.wait_with_output().unwrap();
    let rows = questions();
    assert_eq!((rows.len(), rows[0].0.as_str(), rows[0].2.as_str()), (1, "from-the-mac:user", "Plan the Porto trip"),
        "{} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    assert_eq!(title(), "Plan the Porto trip");
    assert!(given().contains("Porto") && !given().contains("Lisbon") && !given().contains("hotel"), "{}", given());
    assert!(!app.native("load_run_identity", json!({"run_id": "from-the-mac"})).is_null());

    // The browser edits what the Mac wrote, and an edit of a question that is gone is refused.
    let turns = json!({"fromSeq": rows[0].1, "latestUserSeq": rows[0].1});
    assert_eq!(post(json!({"content": "Plan the Braga trip", "stream": true, "replacement": turns})).0, 200);
    assert_eq!((title().as_str(), questions().len(), questions()[0].2.as_str()), ("Plan the Braga trip", 1, "Plan the Braga trip"));
    assert!(!given().contains("Porto"), "{}", given());
    let (status, refused) = post(json!({"content": "Once more", "stream": true, "replacement": turns}));
    assert_eq!((status, refused.contains("conversation_revision_conflict")), (409, true), "{refused}");
    assert_eq!(questions()[0].2, "Plan the Braga trip");
}
