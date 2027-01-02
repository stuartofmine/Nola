// SPDX-License-Identifier: AGPL-3.0-only
//! One model setting, seen from every place that shows it: a real Web Host and
//! the native command surface work on the same store at the same time.
use super::{isolated_conversation_web, ChildGuard};
use nola_store::Store;
use reqwest::{blocking::Client, Method};
use serde_json::{json, Value};

pub(super) struct App {
    _process: ChildGuard, pub(super) http: Client, pub(super) base: String, pub(super) store: Store,
    pub(super) suite: std::sync::Arc<nola_modules::ModulesSuite>, pub(super) _root: tempfile::TempDir,
}

impl App {
    pub(super) fn new() -> Self { Self::with(tempfile::tempdir().unwrap()) }
    fn with(root: tempfile::TempDir) -> Self {
        let home = root.path().canonicalize().unwrap();
        let (ws, db) = (home.join("work"), home.join("chat.db"));
        std::fs::create_dir(&ws).unwrap();
        let store = Store::open(&db).unwrap();
        nola_app::config::bind_store_vault_path(&store, &home.join("vault.json")).unwrap();
        nola_app::config::save_applied_config(&store, &Default::default()).unwrap();
        let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(store.clone(), ws.clone(), Some(home.clone())));
        let (process, http, base) = isolated_conversation_web(&home, &db, &ws);
        Self { _process: process, http, base, store, suite, _root: root }
    }
    pub(super) fn web(&self, method: Method, path: &str, body: Value) -> Value {
        let mut request = self.http.request(method.clone(), format!("{}{path}", self.base));
        if method != Method::GET { request = request.header("Origin", &self.base).json(&body); }
        let response = request.send().unwrap();
        let (status, text) = (response.status(), response.text().unwrap());
        assert!(status.is_success(), "{method} {path}: {status} {text}");
        serde_json::from_str(&text).unwrap()
    }
    pub(super) fn native(&self, command: &str, args: Value) -> Value {
        nola_app::daemon::dispatch_command(&self.store, &self.suite, command, &args).unwrap_or_else(|e| panic!("{command}: {e:?}"))
    }
    fn models(&self, limits: [u64; 2]) { self.models_at("http://127.0.0.1:9/v1", limits) }
    pub(super) fn models_at(&self, address: &str, limits: [u64; 2]) {
        let current = self.web(Method::GET, "/api/model-profiles", Value::Null);
        let revisions: serde_json::Map<String, Value> = current["profiles"].as_array().unwrap().iter()
            .map(|p| (p["id"].as_str().unwrap().to_owned(), p["revision"].clone())).collect();
        let model = |id: &str, name: &str, limit: u64| json!({"id": id, "modelName": name, "priority": 10, "parameters": {"maxContextLength": limit}});
        self.web(Method::POST, "/api/model-profiles/catalog/replace", json!({"expectedRevisions": revisions, "endpoints": [{
            "id": "shared", "name": "Shared", "baseURL": address, "wireProtocol": "chat_completions",
            "models": [model("draft-a", "model-a", limits[0]), model("draft-b", "model-b", limits[1])],
        }]}));
    }
    fn profile(&self, name: &str) -> Value {
        let listed = self.native("model", json!({"command": {"type": "list_profiles"}}));
        let rows = listed["profiles"].as_array().or_else(|| listed["items"].as_array()).unwrap_or_else(|| panic!("{listed}"));
        rows.iter().find(|p| p["model_name"] == name).unwrap_or_else(|| panic!("{name} in {listed}")).clone()
    }
    /// A model that a phone saved itself. Returns what the phone sends to use it.
    fn pocket(&self, address: &str, parameters: Value) -> Value {
        let saved = self.native("model", json!({"command": {"type": "list_profiles"}}));
        let revision = saved["profiles"].as_array().unwrap().iter().find(|row| row["id"] == "pocket").map_or(json!(0), |row| row["revision"].clone());
        self.native("model", json!({"command": {"type": "upsert_profile", "expected_revision": revision, "input": {
            "id": "pocket", "provider": "openai-compatible", "runtime": "remote", "display_name": "Pocket", "model_name": "pocket-model",
            "parameters_json": parameters.to_string(), "selected": true, "enabled": true, "revision": revision,
            "source_json": json!({"schemaVersion": 2, "endpointID": "pocket-endpoint", "endpointName": "Pocket AI", "baseURL": address,
                "endpointEnabled": true, "modelEnabled": true, "wireProtocol": "chat_completions", "capabilities": ["chat"],
                "executionCapabilities": {"toolCalls": true, "samplingParameters": true, "reasoning": true},
                "reasoning": {"control": "effort", "efforts": ["low", "medium", "high"]}}).to_string(),
        }}}));
        json!({"profile_id": "pocket", "profile_revision": self.profile("pocket-model")["revision"], "api_key": "k"})
    }
    /// Runs a turn as a phone does, and waits until it is over.
    fn phone_turn(&self, chat: &str, route: &Value, text: &str, more: Value) -> Result<(), String> {
        let mut body = json!({"conversation_id": chat, "route": route, "prompt": text, "mobile_safe_builtins": true, "locale": "en"});
        for (key, value) in more.as_object().into_iter().flatten() { body[key] = value.clone(); }
        let turn = nola_app::core_agent_turn::CoreAgentTurnPump::start(self.store.clone(), self.suite.clone(), self.suite.workspace_root.clone(), &body)?;
        while !matches!(turn.poll(5_000)["kind"].as_str(), Some("turn_completed" | "turn_failed" | "error" | "eof")) {}
        Ok(())
    }
    fn native_bot(&self, id: &str) -> Value { self.native("bot_get", json!({"id": id}))["bot"].clone() }
    fn web_bot(&self, id: &str) -> Value { self.web(Method::GET, &format!("/api/bots/{id}"), Value::Null)["bot"].clone() }
    fn settings(&self, conversation: &str) -> Value {
        let loaded = self.native("load_conversation", json!({"conversation_id": conversation, "header_only": true}));
        let raw = loaded["settings_json"].as_str().or_else(|| loaded["conversation"]["settings_json"].as_str()).unwrap_or_else(|| panic!("{loaded}"));
        serde_json::from_str(raw).unwrap()
    }
    pub(super) fn cursor(&self) -> Value { self.native("changes_since", json!({}))["cursor"].clone() }
    /// Without "activity": it tells of the whole process, so also of the tests that run beside this one.
    pub(super) fn topics(&self, cursor: &Value) -> String {
        let mut topics = self.native("changes_since", json!({"cursor": cursor}))["topics"].clone();
        topics.as_array_mut().unwrap().retain(|topic| topic != "activity");
        topics.to_string()
    }
}

/// Web lists its saved drafts, native pickers list catalog profiles. Each must see
/// the model the other one chose, and the conversations of the Bot must follow.
#[test]
fn real_bot_model_is_shared_by_web_and_native_e2e() {
    let app = App::new();
    app.models([32_000, 64_000]);
    let (a, b) = (app.profile("model-a")["id"].clone(), app.profile("model-b")["id"].clone());

    let created = app.web(Method::POST, "/api/bots", json!({"name": "Shared", "model_override": "draft-b"}))["bot"].clone();
    let id = created["id"].as_str().unwrap();
    assert_eq!(created["model_override"], "draft-b");
    assert_eq!(app.native_bot(id)["model_override"], b);
    let conversation = app.native("bot_conversation_create", json!({"bot_id": id}))["conversation_id"].as_str().unwrap().to_owned();
    let settings = app.settings(&conversation);
    assert_eq!(settings["modelSelectionID"], format!("configured:{}", b.as_str().unwrap()));
    assert_eq!(settings["botModelOverride"], b);

    let before = app.cursor();
    let saved = app.native("bot_upsert", json!({"id": id, "model_override": a}));
    assert_eq!(saved["bot"]["model_override"], a);
    assert_eq!(app.web_bot(id)["model_override"], "draft-a");
    assert_eq!(app.settings(&conversation)["modelSelectionID"], format!("configured:{}", a.as_str().unwrap()));
    assert!(app.topics(&before).contains("agents"), "{}", app.topics(&before));

    // A model that is gone stays named, and every client is told.
    app.native("bot_upsert", json!({"id": id, "model_override": "gone"}));
    for bot in [app.native_bot(id), app.web_bot(id)] {
        assert_eq!((&bot["model_override"], &bot["model_missing"]), (&json!("gone"), &json!(true)));
    }
}

/// A context limit has one owner. Changing it on Web is what native reads next,
/// and open clients are told.
#[test]
fn real_context_limit_change_reaches_native_and_change_feed_e2e() {
    let app = App::new();
    app.models([32_000, 64_000]);
    let limit = || app.profile("model-a")["parameters_json"].as_str()
        .map(|raw| serde_json::from_str::<Value>(raw).unwrap()["maxContextLength"].clone()).unwrap();
    assert_eq!(limit(), 32_000);
    let before = app.cursor();
    app.models([48_000, 64_000]);
    assert_eq!(limit(), 48_000);
    assert!(app.topics(&before).contains("models"), "{}", app.topics(&before));
}

/// The model a subagent uses is edited on Web and on native settings pages.
/// Each reads the other's choice and is told about it.
#[test]
fn real_subagent_routing_is_shared_by_web_and_native_e2e() {
    let app = App::new();
    app.models([32_000, 64_000]);
    let native = || app.native("get_product_setting", json!({"key": "chat.subagent_routing"}))["value_json"].to_string();
    let before = app.cursor();
    app.web(Method::POST, "/api/models/config", json!({"fastModel": "model-a"}));
    assert!(native().contains("model-a"), "{}", native());
    let from_web = app.topics(&before);
    let before = app.cursor();
    app.native("put_product_setting", json!({
        "key": "chat.subagent_routing", "value_json": json!({"fastModel": "model-b"}).to_string(), "updated_at_ms": 1,
    }));
    let shown = app.web(Method::GET, "/api/models/config", Value::Null)["llm"].clone();
    assert!(shown["fastModel"] == "model-b" || shown["fast_model"] == "model-b", "{shown}");
    let from_native = app.topics(&before);
    assert!(from_web.contains("\"settings\"") && from_native.contains("\"settings\""), "web {from_web}, native {from_native}");
}

/// Every page names the same running version, and a source keeps one type name.
#[test]
fn real_version_and_source_kind_have_one_name_e2e() {
    let app = App::new();
    let running = env!("CARGO_PKG_VERSION");
    assert_eq!(app.web(Method::GET, "/api/health", Value::Null)["version"], running);
    assert_eq!(app.native("health", json!({}))["version"], running);
    let folder = app.suite.workspace_root.join("notes");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("a.md"), "First note").unwrap();
    let saved = app.web(Method::POST, "/api/data-sources", json!({
        "id": "notes", "name": "Notes", "kind": "localFolder", "location": folder, "accessPolicy": "defaultEnabled",
    }));
    assert_ne!(saved["ok"], false, "{saved}");
    let listed = app.web(Method::GET, "/api/data-sources", Value::Null)["data_sources"][0]["kind"].clone();
    let policy = app.web(Method::GET, "/api/security/policy", Value::Null)["data_boundary"]["data_sources"][0]["kind"].clone();
    assert_eq!((listed, policy), (json!("localFolder"), json!("localFolder")));
}

/// Settings written outside the page that shows them, by the CLI or another
/// client, must reach that page as well.
#[test]
fn real_settings_from_elsewhere_announce_themselves_e2e() {
    let app = App::new();
    let expect = |topic: &str, change: &dyn Fn()| {
        let before = app.cursor();
        change();
        assert!(app.topics(&before).contains(&format!("\"{topic}\"")), "{topic} in {}", app.topics(&before));
    };
    expect("models", &|| {
        let mut config = nola_app::config::load_active_config(&app.store);
        let mut connection = config.llm.connections.first().cloned().unwrap_or_default();
        connection.id = "from-cli".into();
        config.llm.connections.push(connection);
        nola_app::config::save_applied_config(&app.store, &config).unwrap();
    });
    expect("notifications", &|| { app.native("notifications_preferences_patch", json!({"patch": {"cooldown_secs": 90}})); });
    expect("devices", &|| {
        app.web(Method::POST, "/api/relay/config", json!({"relays": ["wss://relay.example.com/ws"]}));
    });
    // The privacy page names every connection and source.
    expect("permissions", &|| { app.models([32_000, 64_000]); });
    expect("permissions", &|| {
        let folder = app.suite.workspace_root.join("notes");
        std::fs::create_dir(&folder).unwrap();
        app.web(Method::POST, "/api/data-sources", json!({"name": "Notes", "kind": "localFolder", "location": folder, "accessPolicy": "defaultEnabled"}));
    });
    expect("permissions", &|| {
        nola_app::security_policy::patch_security_policy(&app.store, &json!({"domain_policies": {"network": "deny"}})).unwrap();
    });
}

/// Two pages edit the commands that need no question. Neither brings back what the other removed.
#[test]
fn real_command_prefixes_are_edited_one_by_one_e2e() {
    let app = App::new();
    let web = |patch: Value| app.web(Method::PATCH, "/api/security/policy", patch)["saved_rules"]["bash_prefixes"].clone();
    let native = |patch: Value| app.native("security_policy_patch", patch)["saved_rules"]["bash_prefixes"].clone();
    assert_eq!(web(json!({"bash_prefixes_add": ["git status", "cargo test"]})), json!(["git status", "cargo test"]));
    assert_eq!(native(json!({"bash_prefixes_remove": ["git status"]})), json!(["cargo test"]));
    assert_eq!(web(json!({"bash_prefixes_add": ["ls", "ls", "cargo test"]})), json!(["cargo test", "ls"]));
    assert_eq!(native(json!({"input": {"bash_prefixes_add": ["pwd"]}})), json!(["cargo test", "ls", "pwd"]));
    assert_eq!(web(json!({"pii_redaction_mode": "always"})), json!(["cargo test", "ls", "pwd"]));
    assert_eq!(web(json!({"bash_prefixes": ["one"]})), json!(["one"]));
}

/// The Web and the Mac save the shared folders by different routes. Both refuse
/// a folder that cannot be shared, and neither undoes what the other changed.
#[test]
fn real_shared_folders_are_checked_and_merged_e2e() {
    let app = App::new();
    let home = app._root.path().canonicalize().unwrap();
    let made = |name: &str| {
        let dir = home.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir.display().to_string()
    };
    let (one, two, three) = (made("one"), made("two"), made("three"));
    let policy = |patch: Value| app.web(Method::PATCH, "/api/security/policy", patch)["tool_policy"]["shared_root_dirs"].clone();
    let agent = |patch: Value| app.web(Method::POST, "/api/agent/settings", patch)["allowed_dirs"].clone();
    assert_eq!(policy(json!({"shared_root_dirs_add": [one, two]})), json!([one, two]));
    // The Mac adds a folder to the list it read before the Web took one away.
    assert_eq!(policy(json!({"shared_root_dirs_remove": [one]})), json!([two]));
    assert_eq!(agent(json!({"shared_root_dirs": [one, two, three], "shared_root_dirs_baseline": [one, two]})), json!([two, three]));
    // An older client sends the whole list, and it is taken as it is.
    assert_eq!(agent(json!({"shared_root_dirs": [one, two]})), json!([one, two]));
    // A folder gone from the disk blocks no other change and can be taken off the list.
    std::fs::remove_dir(&one).unwrap();
    assert_eq!(policy(json!({"shared_root_dirs_add": [three]})), json!([one, two, three]));
    assert_eq!(policy(json!({"shared_root_dirs_remove": [one]})), json!([two, three]));

    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    let secret = home.join(".ssh").display().to_string();
    for (path, status) in [(one.as_str(), 404), (secret.as_str(), 403)] {
        for patch in [json!({"default_workspace_dir": path}), json!({"shared_root_dirs_add": [path]}), json!({"allowed_dirs": [path]})] {
            for (method, route) in [(Method::PATCH, "/api/security/policy"), (Method::POST, "/api/agent/settings")] {
                let answer = app.http.request(method, format!("{}{route}", app.base)).header("Origin", &app.base).json(&patch).send().unwrap();
                assert_eq!(answer.status().as_u16(), status, "{route} {patch}");
            }
        }
    }
    assert_eq!(policy(json!({"default_workspace_dir": two})), json!([two, three]));
    let saved = app.web(Method::GET, "/api/agent/settings", Value::Null);
    assert_eq!((&saved["default_workspace_dir"], &saved["allowed_dirs"]), (&json!(two), &json!([two, three])));
    assert!(saved.get("shared_root_dirs_add").is_none());
}

/// A file added by one client, or a skill saved by it, reaches the pages other
/// clients already have open.
#[test]
fn real_files_and_skills_announce_themselves_e2e() {
    let app = App::new();
    let conversation = app.web(Method::POST, "/api/chat/conversations", json!({"title": "Files"}));
    let id = conversation["conversation_id"].as_str().or_else(|| conversation["conversationId"].as_str())
        .or_else(|| conversation["id"].as_str()).unwrap_or_else(|| panic!("{conversation}")).to_owned();
    let before = app.cursor();
    app.web(Method::POST, &format!("/api/chat/conversations/{id}/resources"), json!({
        "resourceId": "notes", "displayName": "notes.txt", "mimeType": "text/plain", "dataBase64": "bm90ZXM=",
    }));
    assert_eq!(app.topics(&before), r#"["conversation_state"]"#);

    let before = app.cursor();
    app.suite.store.with_write_tx(|tx| nola_modules::skills::write_skill(tx, json!({
        "id": "team-style", "display_name": "Team style", "enabled": true, "content": "Be brief.",
    }))).unwrap();
    assert_eq!(app.topics(&before), r#"["capabilities"]"#);

    // An editor or an agent can also write these files itself.
    for (path, text, topic) in [
        (".nola/skills/by-hand/SKILL.md", "---\nname: by-hand\ndescription: One\n---\nx", "capabilities"),
        (".nola/skills/by-hand/SKILL.md", "---\nname: by-hand\ndescription: Another\n---\nx", "capabilities"),
        (".nola/hooks.json", r#"[{"event":"Stop","command":"true"}]"#, "settings"),
    ] {
        let (before, file) = (app.cursor(), app.suite.user_home.as_ref().unwrap().join(path));
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.topics(&before) != format!("[\"{topic}\"]") {
            assert!(std::time::Instant::now() < end, "{path}: {}", app.topics(&before));
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    let skills = app.web(Method::GET, "/api/skills", Value::Null).to_string();
    assert!(skills.contains("Another"), "{skills}");

    // A page names the hook it adds or removes, so it cannot undo one it has not seen yet.
    let hook = |command: &str| json!({"event": "Stop", "command": command});
    let edit = |action: &str, command: &str| {
        let saved = app.web(Method::POST, "/api/settings/hooks", json!({"action": action, "hook": hook(command)}));
        saved["user_hooks"].as_array().unwrap().iter().map(|hook| hook["command"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
    };
    assert_eq!(edit("add", "echo two"), ["true", "echo two"]);
    assert_eq!(edit("add", "echo two"), ["true", "echo two"]);
    assert_eq!(edit("remove", "true"), ["echo two"]);
    assert_eq!(edit("remove", "gone"), ["echo two"]);

    // A slip of the pen in the file is not an empty list that may be written over.
    let (file, typo) = (app.suite.user_home.as_ref().unwrap().join(".nola/hooks.json"), r#"[{"event":"Stop","command":"mine"},]"#);
    std::fs::write(&file, typo).unwrap();
    let refused = app.http.post(format!("{}/api/settings/hooks", app.base)).header("Origin", &app.base)
        .json(&json!({"action": "add", "hook": hook("echo two")})).send().unwrap();
    assert_eq!(refused.status(), 400);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), typo);
}

/// The agent's tool and a native client write automations in different shapes. Each
/// must read the other's schedule, or a task made in a chat never runs on a phone.
#[test]
fn real_automation_schedule_is_shared_by_agent_and_native_e2e() {
    let app = App::new();
    let registry = app.suite.tool_registry();
    let context = nola_tools::ToolContext::new(app._root.path().join("work"));
    let tool = |args: Value| {
        let result = registry.get("automation_manage").unwrap().execute(&context, args);
        assert!(!result.is_error, "{result:?}");
        result.payload.to_model_value()
    };
    let native = |command: Value| app.native("automation", json!({"command": {"type": "definition", "command": command}}));
    let listed = |id: &str| native(json!({"type": "list"}))["definitions"].as_array().unwrap().iter()
        .find(|item| item["id"] == id).unwrap_or_else(|| panic!("{id}")).clone();

    let before = app.cursor();
    let created = tool(json!({"action": "create", "id": "drink", "name": "Drink", "delay_seconds": 3600, "prompt": "Remind me to drink"}));
    assert!(app.topics(&before).contains("automations"), "{}", app.topics(&before));
    let view = listed("drink")["view"].clone();
    assert_eq!((&view["frequency"], &view["run_at_ms"], &view["userPrompt"], &view["timezone"]),
        (&json!("once"), &created["run_at_ms"], &json!("Remind me to drink"), &json!("UTC")), "{view}");

    // The shape a phone writes: its own execution binding plus the schedule in Core fields.
    let spec = json!({"kind": "agent", "spec": {"prompt": "Review", "execution_scope": {"kind": "device_local", "host_id": "phone"}}});
    native(json!({"type": "upsert", "input": {
        "id": "review", "name": "Review", "enabled": true, "execution_spec": spec, "metadata_json": "{}",
        "userPrompt": "Review", "format": "agent", "frequency": "weekly", "weekday": 2, "time": "08:30", "timezone": "Asia/Shanghai",
    }}));
    let items = tool(json!({"action": "list"}));
    let review = items["automations"].as_array().unwrap().iter().find(|item| item["id"] == "review").unwrap();
    assert_eq!((&review["prompt"], &review["schedule"], &review["timezone"]), (&json!("Review"), &json!("30 8 * * 1"), &json!("Asia/Shanghai")), "{review}");

    tool(json!({"action": "disable", "id": "review"}));
    let paused = listed("review");
    assert_eq!((&paused["enabled"], &paused["execution_spec"]), (&json!(false), &spec), "{paused}");
    tool(json!({"action": "delete", "id": "review"}));
    assert!(native(json!({"type": "list"}))["definitions"].as_array().unwrap().iter().all(|item| item["id"] != "review"));
}

/// A memory the agent saved is recalled in chats, so the profile page of a phone must
/// list it once, in the right section, and be able to edit and remove it.
#[test]
fn real_agent_memory_reaches_native_profile_e2e() {
    let app = App::new();
    let registry = app.suite.tool_registry();
    let context = nola_tools::ToolContext::new(app._root.path().join("work"));
    let save = |content: &str, kind: &str| {
        let result = registry.get("memory_save").unwrap().execute(&context, json!({"content": content, "kind": kind, "scope": "global"}));
        assert!(!result.is_error, "{result:?}");
    };
    save("Lives in Kyoto", "fact");
    save("Prefers oolong tea", "preference");
    let memory = |command: Value| app.native("memory", json!({"command": command}));
    let list = || memory(json!({"type": "list", "limit": 100}))["records"].as_array().unwrap().clone();
    let section = |rows: &[Value], text: &str| rows.iter().find(|row| row["record"]["content"] == text).map(|row| row["profile_section"].clone());
    let rows = list();
    assert_eq!(section(&rows, "Lives in Kyoto"), Some(json!("long_term")), "{rows:?}");
    assert_eq!(section(&rows, "Prefers oolong tea"), Some(json!("user_preferences")), "{rows:?}");
    let found = memory(json!({"type": "recall", "input": {"query": "oolong", "limit": 50}}));
    assert_eq!(found["records"].as_array().unwrap().iter().filter(|row| row["record"]["content"] == "Prefers oolong tea").count(), 1, "{found}");

    // The page saves everything it read, without the entry the user removed.
    let kept: Vec<_> = rows.iter().filter(|row| row["record"]["content"] != "Lives in Kyoto").map(|row| json!({"record": row["record"]})).collect();
    memory(json!({"type": "replace", "expected": rows, "candidates": kept, "intent": "explicit_user"}));
    let rows = list();
    assert_eq!((section(&rows, "Lives in Kyoto"), section(&rows, "Prefers oolong tea")), (None, Some(json!("user_preferences"))), "{rows:?}");
}

/// Built-in experts read in the user's language in every client, until the user writes
/// their own text. The saved name, which mentions use, never changes by itself, and an
/// edited expert stays where it was in the list.
#[test]
fn real_builtin_expert_translations_reach_web_and_native_e2e() {
    let app = App::new();
    const ID: &str = "33333333-3333-4333-8333-333333333303";
    let native = |command: Value| app.native("agent_room", json!({"command": command}));
    let directory = || native(json!({"type": "directory"}));
    let find = |rows: &Value| rows.as_array().unwrap().iter().find(|row| row["id"] == ID).unwrap().clone();
    let phone = |payload: &Value| find(&payload["agents"]);
    let web = || find(&app.web(Method::GET, "/api/agent-rooms", Value::Null)["experts"]);

    let order = || {
        let ids = |rows: &Value| rows.as_array().unwrap().iter().map(|row| row["id"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        (ids(&directory()["agents"]), ids(&app.web(Method::GET, "/api/agent-rooms", Value::Null)["experts"]))
    };

    let before = directory();
    let (seen, page) = (phone(&before), web());
    let placed = order();
    assert!(placed.0 == placed.1 && placed.0.is_sorted(), "{placed:?}");
    let chinese = seen["localized"]["name"]["zh-Hans"].as_str().unwrap_or_else(|| panic!("{seen}"));
    assert_ne!(chinese, seen["name"].as_str().unwrap(), "{seen}");
    assert_eq!((&seen["name"], &seen["localized"]), (&page["name"], &page["localized"]));

    native(json!({"type": "configure_agent", "input": {
        "id": ID, "name": "Lin", "description": seen["description"], "availability": "active", "defaults": seen["defaults"],
        "expected_directory_revision": before["revision"], "expected_agent_revision": seen["revision"], "updated_at_ms": 1,
    }}));
    for expert in [phone(&directory()), web()] {
        assert_eq!(expert["name"], "Lin", "{expert}");
        assert!(expert["localized"]["name"].is_null() && expert["localized"]["description"].is_object(), "{expert}");
    }
    assert_eq!(order(), placed);
}

/// Built-in skill summaries are translated once, in Core. Text the user wrote is never replaced,
/// and an edited skill stays where it was in the list.
#[test]
fn real_builtin_skill_summaries_come_from_core_e2e() {
    let app = App::new();
    let phone = || app.native("skill", json!({"command": {"type": "list_editors"}}))["skills"].as_array().unwrap().iter()
        .map(|row| row["record"].clone()).find(|row| row["display_name"] == "debugging").unwrap();
    let web = || app.web(Method::GET, "/api/agent/settings?view=capabilities", Value::Null)["skills"].as_array().unwrap().iter()
        .find(|row| row["name"] == "debugging").unwrap().clone();

    let order = || app.native("skill", json!({"command": {"type": "list_editors"}}))["skills"].as_array().unwrap().iter()
        .map(|row| row["record"]["id"].clone()).collect::<Vec<_>>();

    let placed = order();
    let (seen, page) = (phone(), web());
    let chinese = seen["localized"]["summary"]["zh-Hans"].as_str().unwrap_or_else(|| panic!("{seen}"));
    assert_ne!(chinese, seen["summary"].as_str().unwrap(), "{seen}");
    assert_eq!(seen["localized"], page["localized"], "{page}");

    let mut edited = seen.clone();
    edited["summary"] = json!("How we debug here");
    app.native("skill", json!({"command": {"type": "upsert", "record": edited}}));
    let (seen, page) = (phone(), web());
    assert_eq!((&seen["summary"], &page["description"]), (&json!("How we debug here"), &json!("How we debug here")));
    assert!(seen["localized"]["summary"].is_null() && page["localized"]["summary"].is_null(), "{seen}\n{page}");
    assert!(seen["localized"]["display_name"].is_object() && seen["localized"] == page["localized"], "{seen}\n{page}");
    assert_eq!(order(), placed);
}

/// The Skills lie in Core, so a browser, a phone and the terminal show the same ones in every language. Data of earlier
/// versions stays valid: what the person rewrote, switched off or removed, and the names that Bots still hold.
#[test]
fn real_shipped_skills_are_one_set_for_every_client_e2e() {
    let app = App::new();
    let saved = |id: &str, name: &str, link: &str, text: &str, version: &str, enabled: bool| json!({
        "id": id, "source": "built_in", "version": version, "display_name": name, "summary": "Polish it", "category": "workspace", "instructions_ref": link,
        "instructions_text": text, "required_tools": [], "default_mode": "inline", "enabled": enabled, "revision": 3, "created_at_ms": 1, "updated_at_ms": 2,
    });
    for record in [
        // The Mac app kept its own copies, and a changed one in a folder.
        saved("nature-polishing", "nature-polishing", "file:///Applications/Nola.app/NolaBuiltInSkills.bundle/nature-polishing/SKILL.md", "An old text", "v1-a", true),
        saved("excel-workbook-authoring", "excel-workbook-authoring", "file:///Users/me/.nola/built-in-skill-overrides/excel/SKILL.md", "Always use euros.", "v1-b", false),
        // Core itself used these names before.
        saved("22222222-2222-4222-8222-222222222201", "code-review", "builtin://code-review", "An old text", "1.0.0", false),
        saved("22222222-2222-4222-8222-222222222204", "deep-research", "builtin://deep-research", "Ask the library first.", "7c1f", true),
    ] { app.store.put_module_record("skill", record["id"].as_str().unwrap(), &record).unwrap(); }
    app.store.set_kv("product_setting:skill.builtin.hidden", &json!({"__nola_setting": true, "deleted": false, "revision": 1,
        "value": {"schemaVersion": 1, "ids": ["assist-email"]}, "value_json": "{\"schemaVersion\":1,\"ids\":[\"assist-email\"]}"})).unwrap();

    let listed = || app.native("skill", json!({"command": {"type": "list_editors"}}));
    let phone = |name: &str| listed()["skills"].as_array().unwrap().iter().find(|row| row["record"]["instructions_ref"] == format!("builtin://{name}")).cloned().unwrap_or_default();
    let page = || app.web(Method::GET, "/api/agent/settings?view=capabilities", Value::Null)["skills"].as_array().unwrap().clone();
    let web = |name: &str| page().into_iter().find(|row| row["id"] == name).unwrap_or_default();

    let all = page();
    let kinds = listed()["categories"].as_array().unwrap().clone();
    assert!(kinds.iter().all(|kind| kind["title"].as_object().unwrap().len() == 14), "{kinds:#?}");
    let place = |row: &Value| kinds.iter().position(|kind| row["category_id"] == kind["id"]).unwrap_or_else(|| panic!("{row}"));
    assert!(all.len() >= 28 && all.iter().all(|row| row["built_in"] == true) && all.is_sorted_by_key(place), "{all:#?}");
    let titles: std::collections::HashSet<_> = all.iter().map(|row| row["localized"]["display_name"]["zh-Hans"].as_str().unwrap_or_else(|| panic!("{row}"))).collect();
    assert_eq!(titles.len(), all.len(), "two Skills have the same name");
    assert_eq!(listed()["skills"].as_array().unwrap().len(), all.len());
    assert!(listed()["skills"].as_array().unwrap().iter().filter(|row| row["record"]["updated_at_ms"] == 0)
        .all(|row| row["record"]["id"].as_str().is_some_and(|id| id.len() == 36 && id.as_bytes()[14] == b'4')), "the iPhone needs a UUID");

    let own = |name: &str| json!(nola_modules::shipped_skills::builtin_skills().into_iter().find(|skill| skill.name == name).unwrap().body);
    assert!(web("nature-polishing")["content"] == own("nature-polishing") && own("nature-polishing").as_str().unwrap().len() > 1_000);
    assert_eq!((&web("excel-workbook-authoring")["content"], &web("excel-workbook-authoring")["enabled"]), (&json!("Always use euros."), &json!(false)));
    assert!(web("review-code")["enabled"] == false && web("review-code")["content"] == own("review-code"));
    let research = phone("conduct-deep-research");
    assert_eq!((&research["record"]["instructions_text"], &research["record"]["edited"]), (&json!("Ask the library first."), &json!(["summary", "instructions_text"])));
    assert!(research["record"]["localized"]["display_name"].is_object() && research["record"]["localized"]["summary"].is_null(), "{research}");

    // Its own text comes back. Whether it is on is another matter.
    let reset = app.native("skill", json!({"command": {"type": "reset_built_in", "id": research["record"]["id"], "expected_revision": research["revision"]}}));
    assert_eq!(reset["record"]["edited"], json!([]), "{reset}");
    assert!(web("conduct-deep-research")["content"] == own("conduct-deep-research"));
    assert!(web("conduct-deep-research")["localized"]["summary"].is_object());

    // The Mac app had put one away. It comes back for everyone.
    assert_eq!((web("assist-email"), &listed()["removed_built_ins"]), (Value::Null, &json!(1)));
    let figma = phone("collaborate-in-figma");
    app.native("skill", json!({"command": {"type": "delete", "id": figma["record"]["id"], "expected_revision": figma["revision"]}}));
    assert_eq!((web("collaborate-in-figma"), &listed()["removed_built_ins"]), (Value::Null, &json!(2)));
    app.web(Method::POST, "/api/skills/restore", json!({}));
    assert_eq!((&web("assist-email")["enabled"], &web("collaborate-in-figma")["enabled"], &listed()["removed_built_ins"]), (&json!(true), &json!(true), &json!(0)));
    assert_eq!(web("excel-workbook-authoring")["content"], "Always use euros.");
    let record = web("excel-workbook-authoring")["record_id"].as_str().unwrap().to_owned();
    app.web(Method::POST, &format!("/api/skills/{record}/reset"), json!({}));
    assert_eq!((&web("excel-workbook-authoring")["content"], &web("excel-workbook-authoring")["enabled"]), (&own("excel-workbook-authoring"), &json!(false)));

    // A Bot from before this change holds the earlier name.
    let bot = app.native("bot_upsert", json!({"name": "Reviewer", "capabilities": {"skills": ["tdd", "writing-polish"]}}))["bot"]["id"].clone();
    let chat = app.native("bot_conversation_create", json!({"bot_id": bot}))["conversation_id"].clone();
    let shown = app.web(Method::POST, "/api/chat/slash-commands/execute", json!({"conversation_id": chat, "input": "/skills", "locale": "zh-Hans"}));
    let rows = shown["output"].as_str().unwrap();
    assert!(rows.starts_with("沟通\n• 文字润色") && rows.contains("\n\n开发与工具\n• 软件测试  (test-software)") && rows.lines().count() == 5, "{rows}");
}

/// Other tools keep their Skills in folders of a project. Nola shows them switched off, next to its own. The Mac app once noted
/// with a copy whether one is on, and a Bot may hold the path.
#[test]
fn real_skills_in_project_folders_are_offered_e2e() {
    let app = App::new();
    let work = app.suite.workspace_root.clone();
    let write = |folder: &str, name: &str| {
        std::fs::create_dir_all(work.join(folder)).unwrap();
        std::fs::write(work.join(folder).join("SKILL.md"), format!("---\nname: {name}\ndescription: From {folder}\n---\nDo it.")).unwrap();
    };
    write(".nola/skills/release", "release");
    write(".claude/skills/changelog", "changelog");
    write(".agents/skills/release", "release");
    write("skills/debugging", "debugging");
    write(".codex/skills/old notes", "old notes");
    let noted = work.join(".codex/skills/old notes/SKILL.md");
    app.store.put_module_record("skill", "noted", &json!({"id": format!("workspace:skill:{}", noted.display()), "source": "user", "display_name": "old notes", "summary": "",
        "instructions_ref": url::Url::from_file_path(&noted).unwrap().as_str(), "instructions_text": "A copy", "enabled": true, "revision": 1, "created_at_ms": 1, "updated_at_ms": 1})).unwrap();

    let all = || app.native("skill", json!({"command": {"type": "library"}}))["skills"].as_array().unwrap().clone();
    let one = |id: &str| { let mut found: Vec<_> = all().into_iter().filter(|row| row["id"] == id || row["name"] == id).collect(); assert_eq!(found.len(), 1, "{found:#?}"); found.remove(0) };
    let on = |id: &str| one(id)["enabled"] == true;
    assert_eq!((on("release"), on("changelog"), on("old notes"), on("debugging")), (true, false, true, true));
    assert!(one("release")["path"].as_str().unwrap().contains(".nola") && one("debugging")["source"] == "builtin");
    assert!(one("changelog")["category"] == "custom" && one("changelog")["body"].is_null());

    app.native("skill", json!({"command": {"type": "set_enabled", "id": "changelog", "enabled": true}}));
    app.native("skill", json!({"command": {"type": "set_enabled", "id": "old notes", "enabled": false}}));
    assert_eq!((on("release"), on("changelog"), on("old notes"), on("debugging")), (true, true, false, true));
    let page = app.web(Method::GET, "/api/agent/settings?view=capabilities", Value::Null);
    let seen = page["skills"].as_array().unwrap().iter().find(|row| row["id"] == "changelog").unwrap();
    assert!(seen["enabled"] == true && seen["content"].as_str().unwrap().contains("Do it."), "{seen}");

    app.native("skill", json!({"command": {"type": "set_enabled", "id": "old notes", "enabled": true}}));
    let held = format!("workspace:skill:{}", noted.display());
    let bot = app.native("bot_upsert", json!({"name": "Writer", "workspace_path": work, "capabilities": {"skills": [held]}}))["bot"]["id"].clone();
    let chat = app.native("bot_conversation_create", json!({"bot_id": bot}))["conversation_id"].clone();
    let shown = app.web(Method::POST, "/api/chat/slash-commands/execute", json!({"conversation_id": chat, "input": "/skills", "locale": "en"}));
    assert!(shown["output"].as_str().unwrap().starts_with("• old notes"), "{shown}");
}

/// A Skill brings its own programs. The model gets their folder from `skill_load`, and the document that they write is real.
#[test]
fn real_shipped_skill_writes_a_word_document_e2e() {
    use std::io::{BufRead, Write};
    // The sandbox of the shell has a /tmp of its own.
    let app = App::with(tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap());
    let home = app._root.path().canonicalize().unwrap();
    let project = home.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    app.models_at(&format!("http://{}/v1", server.server_addr().to_ip().unwrap()), [64_000, 64_000]);
    let told = std::sync::Arc::new(std::sync::Mutex::new((Vec::<String>::new(), String::new())));
    let kept = told.clone();
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
        let results: Vec<String> = body["messages"].as_array().into_iter().flatten().filter(|row| row["role"] == "tool")
            .map(|row| row["content"].as_str().map_or_else(|| row["content"].to_string(), str::to_owned)).collect();
        let folder = |at: usize| results[at].split_once("\"base_directory\":").and_then(|(_, rest)| rest.split('"').nth(1)).unwrap_or("nowhere").to_owned();
        let call = match results.len() {
            0 => Some(("skill_load", json!({"name": "word-document-authoring"}))),
            1 => Some(("write_file", json!({"path": "pilot.json", "content": json!({"title": "Ferry pilot", "blocks": [
                {"type": "heading", "level": 1, "text": "Timing"}, {"type": "paragraph", "text": "Leave at 06:58."},
                {"type": "table", "columns": ["Service", "Departure"], "rows": [["Trial", "06:58"]]},
            ]}).to_string()}))),
            2 => Some(("bash", json!({"command": format!("python3 \"{}/scripts/create_document.py\" --spec pilot.json --output pilot.docx", folder(0))}))),
            3 => Some(("skill_load", json!({"name": "nature-writing"}))),
            4 => Some(("read_file", json!({"path": format!("{}/../nature-shared/core/terminology-ledger.md", folder(3))}))),
            _ => None,
        };
        *kept.lock().unwrap() = (results, body["messages"].to_string());
        let (delta, end) = match call {
            Some((name, args)) => (json!({"tool_calls": [{"index": 0, "id": nola_types::new_id(), "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}), "tool_calls"),
            None => (json!({"content": "All done."}), "stop"),
        };
        let _ = request.respond(tiny_http::Response::from_string(format!(
            "data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}),
        )).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    let chat = app.native("create_conversation", json!({"title": "Ferry", "workspace_root": project}))["id"].as_str().unwrap().to_owned();
    let mut worker = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["run", "--json", "--host-request-stdin", "--session", &chat, "--db"]).arg(home.join("chat.db"))
        .env("HOME", &home).current_dir(&app.suite.workspace_root)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
    let mut input = worker.stdin.take().unwrap();
    writeln!(input, "{}", json!({"prompt": "Write it down", "submission_id": "ferry", "user_message_id": "ferry:user",
        "assistant_message_id": "ferry:assistant", "connection_id": "shared", "model_id": "model-a", "permission_profile": "cautious"})).unwrap();
    for line in std::io::BufReader::new(worker.stdout.take().unwrap()).lines() {
        let event: Value = serde_json::from_str(&line.unwrap()).unwrap_or_default();
        if event["type"] == "permission_requested" {
            writeln!(input, "{}", json!({"type": "permission_response", "request_id": event["request_id"], "decision": "allow_once"})).unwrap();
        }
    }
    drop(input);
    assert!(worker.wait().unwrap().success());
    let (told, prompt) = told.lock().unwrap().clone();
    assert!(prompt.contains("- word-document-authoring: Create or edit Word documents"), "the model does not know the Skill");
    assert!(told[0].contains("\"workspace_root\"") && told[0].contains("python3 (standard library)") && !told[0].contains("localized"), "{}", told[0]);
    assert!(told[2].contains("validated") && std::fs::read(project.join("pilot.docx")).unwrap().starts_with(b"PK"), "{told:#?}");
    assert!(told[4].to_lowercase().contains("ledger"), "{}", told[4]);
}

/// Archiving on one device files the conversation away on all of them.
#[test]
fn real_archive_is_shared_by_web_native_and_phone_e2e() {
    const DAY: i64 = 86_400_000;
    let app = App::new();
    let id = "7c1f0a52-3f0e-4d7e-9a53-2f4f5f2c9b10";
    let old = nola_types::now_ms() - 30 * DAY;
    app.store.upsert_session(&nola_types::Session {
        id: id.into(), title: "Trip notes".into(), workspace_root: String::new(),
        model_connection: None, model_id: None, created_at_ms: old, updated_at_ms: old,
    }).unwrap();
    let path = format!("/api/chat/conversations/{id}/configuration");
    let web = || app.web(Method::GET, &path, Value::Null);
    let native = || {
        let rows = app.native("list_root_conversations", json!({"query": {"directory_only": true}}));
        rows["conversations"].as_array().unwrap().iter().find(|r| r["id"] == id).unwrap().clone()
    };
    let host = app.store.get_kv("host_id").unwrap().unwrap();
    let phone = |fields: Value| {
        let mut body = json!({"expected_host_id": host, "client_id": "phone", "conversation_id": id});
        for (key, value) in fields.as_object().unwrap() { body[key] = value.clone(); }
        app.web(Method::POST, &path, body)["result"].clone()
    };
    let shelf = |row: &Value| (row["isPinned"].as_bool().unwrap(), row["isArchived"].as_bool().unwrap());
    let seen = || {
        let page = phone(json!({"operation": "read", "pin_ids": [id]}));
        let all = [shelf(&web()), shelf(&native()), shelf(&page["pins"][id])];
        assert!(all.iter().all(|one| *one == all[0]), "clients disagree: {all:?}");
        all[0]
    };
    let edit = |row: Value| row["configurationRevision"].clone();

    // It went quiet long ago, so every list folds it away without being told to.
    assert_eq!((seen(), web()["is_auto_archived"].clone()), ((false, false), json!(true)));

    // Taking it out must hold: the waiting period starts again from now.
    let before = native()["updated_at_ms"].clone();
    let taken = app.native("patch_conversation_configuration", json!({"input": {"conversation_id": id,
        "expected_revision": edit(web()), "patch_json": "{\"isArchived\":false}"}}));
    assert_eq!((seen(), web()["is_auto_archived"].clone()), ((false, false), json!(false)));
    assert!(native()["idleSinceMs"].as_i64().unwrap() > old + 29 * DAY);

    // The Mac shows this answer, and its list carries the same fields.
    let list = app.native("projection_snapshot", json!({"scope": {"type": "root_conversations"}}));
    let row = &list["records"].as_array().unwrap().iter().find(|r| r["entity_id"] == id).unwrap()["payload"];
    for field in ["isPinned", "isArchived", "idleSinceMs", "configurationRevision"] {
        assert!(!row[field].is_null(), "{field} missing: {row}");
        assert_eq!(row[field], taken["snapshot"][field], "{field}: {taken}");
    }

    // A phone files it away, a pin takes it back, and neither reorders the list.
    let cursor = app.cursor();
    let saved = phone(json!({"operation": "patch", "expected_revision": edit(web()), "isArchived": true}));
    assert_eq!((shelf(&saved), seen()), ((false, true), (false, true)));
    assert!(app.topics(&cursor).contains("conversations"));
    app.web(Method::PATCH, &path, json!({"expectedRevision": edit(web()), "isPinned": true}));
    assert_eq!(seen(), (true, false));
    app.web(Method::PATCH, &path, json!({"expectedRevision": edit(web()), "isArchived": true}));
    assert_eq!(seen(), (false, true));
    assert_eq!(native()["updated_at_ms"], before);

    // Writing in it again brings it back.
    std::thread::sleep(std::time::Duration::from_millis(5));
    app.store.append_event(id, "user_message", json!({"text": "hello"}), 100).unwrap();
    assert_eq!(seen(), (false, false));
}

/// Core chooses the colour of a Bot and of an expert, so every device shows the same one.
#[test]
fn real_identity_colors_come_from_core_e2e() {
    let app = App::new();
    let known = |color: &Value| nola_types::identity_color::IDENTITY_COLORS.iter().any(|name| color == name);

    let bot = app.web(Method::POST, "/api/bots", json!({"name": "Colourless"}))["bot"].clone();
    let id = bot["id"].as_str().unwrap();
    assert!(known(&bot["avatar_color"]), "{bot}");
    assert_eq!(app.native_bot(id)["avatar_color"], bot["avatar_color"]);
    let conversation = app.native("bot_conversation_create", json!({"bot_id": id}))["conversation_id"].as_str().unwrap().to_owned();
    assert_eq!(app.settings(&conversation)["botAvatarColor"], bot["avatar_color"]);
    // A name from an earlier version of the Web app.
    app.native("bot_upsert", json!({"id": id, "avatar_color": "rose"}));
    assert_eq!(app.web_bot(id)["avatar_color"], "pink");

    let native = || app.native("agent_room", json!({"command": {"type": "directory"}}))["agents"].clone();
    let web = || app.web(Method::GET, "/api/agent-rooms", Value::Null)["experts"].clone();
    let of = |rows: Value, id: &Value| rows.as_array().unwrap().iter().find(|row| row["id"] == *id).unwrap()["color"].clone();
    let (seeded, before) = (native(), app.cursor());
    let expert = seeded[0].clone();
    assert!(seeded.as_array().unwrap().iter().all(|row| known(&row["color"])), "{seeded}");
    assert_eq!(of(web(), &expert["id"]), expert["color"]);
    let changed = if expert["color"] == "pink" { "teal" } else { "pink" };
    let room = app.native("agent_room", json!({"command": {"type": "create", "title": "Colours", "at_ms": 1}}));
    let joined = app.native("agent_room", json!({"command": {"type": "join", "input": {
        "room_id": room["room"]["id"], "expected_room_revision": room["revision"], "agent_id": expert["id"],
        "expected_agent_revision": expert["revision"], "at_ms": 2,
    }}}));
    assert_eq!(joined["room"]["participants"][0]["color"], expert["color"], "{joined}");
    app.web(Method::POST, "/api/agent-rooms", json!({"command": {"type": "configure_agent", "input": {
        "id": expert["id"], "expected_agent_revision": expert["revision"], "name": expert["name"],
        "defaults": expert["defaults"], "color": changed,
    }}}));
    assert_eq!(of(native(), &expert["id"]), changed);
    let read = app.native("agent_room", json!({"command": {"type": "read", "room_id": room["room"]["id"]}}));
    assert_eq!(read["room"]["participants"][0]["color"], changed, "{read}");
    assert!(app.topics(&before).contains("agents"), "{}", app.topics(&before));
}

/// A model that says one word every `pause`.
fn slow_model(words: usize, pause: std::time::Duration) -> String {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || for stream in listener.incoming() {
        let Ok(mut stream) = stream else { return };
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut length, mut line) = (0, String::new());
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") { length = value.trim().parse().unwrap(); }
                line.clear();
            }
            let _ = reader.read_exact(&mut vec![0; length]);
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
            let mut part = |delta: Value, end: Value| {
                let _ = write!(stream, "data: {}\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}));
                let _ = stream.flush();
            };
            for word in 0..words {
                part(json!({"content": format!("word{word} ")}), Value::Null);
                std::thread::sleep(pause);
            }
            part(json!({}), json!("stop"));
        });
    });
    address
}

/// A phone or a second window that shows a chat waits at the Host. It gets the words of a
/// reply as they come, learns of its end at once, and costs nothing while nothing happens.
#[test]
fn real_reply_is_followed_live_from_another_screen_e2e() {
    use std::time::{Duration, Instant};
    let app = App::new();
    app.models_at(&slow_model(40, Duration::from_millis(50)), [32_000, 64_000]);
    let id = app.web(Method::POST, "/api/chat/conversations", json!({"title": "Follow"}))["conversationId"].as_str().unwrap().to_owned();
    let root = format!("/api/chat/conversations/{id}");
    for path in ["progress", "runtime-snapshot"] {
        let read = |seen: &Value, wait: u64| {
            let start = Instant::now();
            let answer = app.web(Method::GET, &format!("{root}/{path}?follow={}&wait_ms={wait}", seen.as_str().unwrap()), Value::Null);
            (answer, start.elapsed())
        };
        let first = app.web(Method::GET, &format!("{root}/{path}"), Value::Null)["follow"].clone();
        let (quiet, waited) = read(&first, 400);
        assert_eq!(quiet["follow"], first, "nothing happened");
        assert!(waited >= Duration::from_millis(400), "answered without news after {waited:?}");

        std::thread::scope(|scope| {
            scope.spawn(|| app.http.post(format!("{}{root}/messages", app.base)).header("Origin", &app.base)
                .header("Accept", "text/event-stream").json(&json!({"content": "go", "stream": true})).send().unwrap().text());
            let (mut seen, mut texts) = (first, Vec::<String>::new());
            loop {
                let (answer, waited) = read(&seen, 5_000);
                assert!(waited < Duration::from_secs(3), "a running reply kept the reader waiting for {waited:?}");
                seen = answer["follow"].clone();
                let live = if path == "progress" { answer.clone() } else { answer["live_turn"].clone() };
                let ended = !texts.is_empty() && (answer["active"] == false || answer["phase"] == "idle");
                if let Some(text) = live["text"].as_str().filter(|text| !text.is_empty()) { texts.push(text.to_owned()); }
                if ended { break; }
            }
            texts.dedup();
            assert!(texts.len() >= 10, "{path} showed only {} steps of 40 words", texts.len());
            assert!(texts.windows(2).all(|pair| pair[1].starts_with(&pair[0])), "{texts:?}");
        });
    }
}

/// A model that opens `plan.txt` when it can, and keeps everything it was sent.
pub(super) fn curious_model() -> (String, std::sync::Arc<std::sync::Mutex<Vec<Value>>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
        let can_read = body["tools"].as_array().is_some_and(|tools| tools.iter().any(|tool| tool["function"]["name"] == "read_file"));
        let asked = body["messages"].as_array().and_then(|rows| rows.last()).is_some_and(|row| row["role"] == "user");
        let (delta, end) = if can_read && asked {
            (json!({"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"plan.txt\"}"}}]}), "tool_calls")
        } else {
            (json!({"content": "All done."}), "stop")
        };
        kept.lock().unwrap().push(body);
        let _ = request.respond(tiny_http::Response::from_string(format!(
            "data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}),
        )).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    (address, seen)
}

/// A chat that a phone holds on a computer: the phone shows how full the context is as the
/// computer counts it, after every answer and after a restart.
#[test]
fn real_context_use_of_a_paired_chat_follows_the_computer_e2e() {
    let app = App::new();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    app.models_at(&format!("http://{}/v1", server.server_addr().to_ip().unwrap()), [32_000, 64_000]);
    std::thread::spawn(move || for (request, input) in server.incoming_requests().zip([2_100, 5_300, 900]) {
        let _ = request.respond(tiny_http::Response::from_string(format!("data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
            json!({"choices": [{"index": 0, "delta": {"content": "Yes."}, "finish_reason": "stop"}]}),
            json!({"choices": [], "usage": {"prompt_tokens": input, "completion_tokens": 3, "prompt_tokens_details": {"cached_tokens": input / 2}}}),
        )).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    let host = app.store.get_kv("host_id").unwrap().unwrap();
    let root = tempfile::tempdir().unwrap();
    let phone_db = root.path().join("phone.db");
    let phone = Store::open(&phone_db).unwrap();
    let on = |store: &Store, command: &str, args: Value| {
        let suite = nola_modules::ModulesSuite::new(store.clone(), root.path().to_path_buf(), None);
        nola_app::daemon::dispatch_command(store, &suite, command, &args)
    };
    let used = |store: &Store| on(store, "load_conversation_context_usage_v1", json!({"conversation_id": "trip"})).unwrap();
    let id = json!({"source_host_id": host, "client_id": "phone", "conversation_id": "trip", "submission_id": "one",
        "assistant_message_id": "one:assistant", "user_message_id": "one:user"});
    let mut request = json!({"expected_host_id": host, "client_id": "phone", "conversation_id": "trip", "submission_id": "one",
        "user_message_id": "one:user", "assistant_message_id": "one:assistant", "content": "Is it sunny?", "permission_profile": "cautious"});
    phone.upsert_session(&nola_types::Session {
        id: "trip".into(), title: "Trip".into(), workspace_root: String::new(), model_connection: None, model_id: None,
        created_at_ms: nola_types::now_ms(), updated_at_ms: nola_types::now_ms(),
    }).unwrap();
    on(&phone, "prepare_remote_submission", json!({"input": id})).unwrap();
    let bound = on(&phone, "bind_remote_submission_request", json!({"identity": id, "request": request})).unwrap();
    app.web(Method::POST, "/api/chat/conversations/trip", json!({"operation": "prepare", "identity": id, "request": request}));
    request["request_digest"] = bound["request_digest"].clone();
    let send = |request: &Value| app.http.post(format!("{}/api/chat/conversations/trip/messages", app.base)).header("Origin", &app.base)
        .header("Accept", "text/event-stream").json(request).send().unwrap().text().unwrap();
    let reply = send(&request);
    let receipt = reply.lines().filter_map(|l| serde_json::from_str::<Value>(l.strip_prefix("data:")?.trim()).ok())
        .find(|v| v["type"] == "submission_receipt").unwrap_or_else(|| panic!("{reply}"))["receipt"].clone();
    on(&phone, "accept_remote_submission_receipt", json!({"receipt": receipt})).unwrap();
    let record = || {
        let answer = app.web(Method::POST, "/api/chat/conversations",
            json!({"operation": "context_usage", "expected_host_id": host, "identity": receipt["admission"]["identity"]}));
        assert_eq!(answer["source_host_id"], host, "{answer}");
        answer["result"].clone()
    };
    let take = |store: &Store, host: &Value, record: &Value| on(store, "accept_remote_run_context_usage", json!({"source_host_id": host, "record": record}));

    let first = record();
    let before = on(&phone, "changes_since", json!({})).unwrap()["cursor"].clone();
    assert_eq!(take(&phone, &host, &first).unwrap(), first);
    let told = on(&phone, "changes_since", json!({"cursor": before})).unwrap()["topics"].to_string();
    assert!(told.contains("conversation_state"), "{told}");
    let (here, there) = (used(&phone), used(&app.store));
    assert_eq!((here["used_tokens"].clone(), here["context_window_tokens"].clone(), here["estimated"].clone()), (json!(2_100), json!(32_000), json!(false)));
    for key in ["usage", "context_breakdown", "conversation_cache_usage", "prompt_token_limit", "auto_compact_threshold", "cache_hit_rate"] {
        assert_eq!(here[key], there[key], "{key}");
    }

    // The computer goes on with the chat. An older record that arrives late changes nothing,
    // and nobody else can speak for the computer.
    send(&json!({"content": "And tomorrow?"}));
    let second = record();
    take(&phone, &host, &second).unwrap();
    take(&phone, &host, &first).unwrap();
    assert!(take(&phone, &json!("someone-else"), &first).is_err());
    let mut empty = second.clone();
    empty["usage"].as_object_mut().unwrap().remove("context");
    assert!(take(&phone, &host, &empty).is_err());
    assert_eq!(used(&Store::open(&phone_db).unwrap())["used_tokens"], 5_300);
    let session = phone.get_session("trip").unwrap().unwrap();
    assert_eq!(nola_app::web_api::sessions_to_conversation_json(&phone, &[session])[0]["tokenUsage"]["used_tokens"], 5_300);

    phone.delete_session("trip").unwrap();
    assert!(phone.list_kv_prefix("remote_context_usage").unwrap().is_empty());
}

/// Every value of the model form reaches the model: from a chat on the Web, from a catalog that an
/// earlier version wrote, after an edit in a native app, and with the values of a run that an app hosts.
#[test]
fn real_every_model_setting_reaches_the_model_e2e() {
    use std::io::Write;
    let app = App::new();
    let (address, seen) = curious_model();
    let save = |protocol: &str, thinking: Value, extra: Value| {
        let current = app.web(Method::GET, "/api/model-profiles", Value::Null);
        let revisions: serde_json::Map<String, Value> = current["profiles"].as_array().unwrap().iter()
            .map(|p| (p["id"].as_str().unwrap().to_owned(), p["revision"].clone())).collect();
        let mut can = json!({"toolCalls": false, "samplingParameters": true, "reasoning": thinking != Value::Null});
        for (key, value) in extra.as_object().unwrap() { can[key] = value.clone(); }
        app.web(Method::POST, "/api/model-profiles/catalog/replace", json!({"expectedRevisions": revisions, "endpoints": [{
            "id": "tuned", "name": "Tuned", "baseURL": address, "wireProtocol": protocol, "models": [{
                "id": "draft", "modelName": "model-a", "capabilities": ["chat"], "executionCapabilities": can, "reasoning": thinking,
                "parameters": {"temperature": 0.3, "topP": 0.8, "maxOutputTokens": 9000, "presencePenalty": 0.5, "frequencyPenalty": 0,
                    "seed": 7, "stopSequences": "END\nFIN"},
            }],
        }]}));
    };
    let chat = app.web(Method::POST, "/api/chat/conversations", json!({"title": "Tuned"}))["conversationId"].as_str().unwrap().to_owned();
    let sent = |text: &str| {
        seen.lock().unwrap().clear();
        app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
            .header("Accept", "text/event-stream").json(&json!({"content": text, "stream": true})).send().unwrap().text().unwrap();
        let bodies = seen.lock().unwrap();
        bodies.iter().find(|body| body["messages"].to_string().contains(text)).unwrap_or_else(|| panic!("{bodies:?}")).clone()
    };
    let full = |body: &Value| {
        assert_eq!((&body["presence_penalty"], &body["seed"], &body["stop"]), (&json!(0.5), &json!(7), &json!(["END", "FIN"])), "{body}");
        assert_eq!((&body["max_completion_tokens"], &body["max_tokens"]), (&json!(9000), &Value::Null), "{body}");
        // Zero is what a provider does by itself. Some refuse a request that says it.
        assert!(body.get("frequency_penalty").is_none(), "{body}");
    };
    let field = json!({"chatOutputTokenField": "max_completion_tokens"});
    save("chat_completions", Value::Null, field.clone());
    full(&sent("first"));

    // Earlier versions kept these values where only the form saw them.
    let mut config = app.store.get_kv("nola_v2_applied_config").unwrap().unwrap();
    let entry = config["llm"]["connections"][0]["models"][0].as_object_mut().unwrap();
    for key in ["presence_penalty", "frequency_penalty", "seed", "stop_sequences", "chat_output_token_field"] {
        assert!(entry.remove(key).is_some(), "{key} in {entry:?}");
    }
    app.store.set_kv("nola_v2_applied_config", &config).unwrap();
    app.store.set_kv("model_parameters_in_catalog", &json!(1)).unwrap();
    assert!(sent("before the move").get("seed").is_none());
    let row = app.profile("model-a");
    full(&sent("after the move"));

    // The native editor shows the same values, and its edit is the next request's.
    let mut parameters: Value = serde_json::from_str(row["parameters_json"].as_str().unwrap()).unwrap();
    assert_eq!((&parameters["seed"], &parameters["stopSequences"]), (&json!(7), &json!("END\nFIN")), "{row}");
    parameters["seed"] = json!(8);
    parameters["stopSequences"] = json!("");
    let mut input = row.clone();
    input["parameters_json"] = json!(parameters.to_string());
    input.as_object_mut().unwrap().remove("parameters");
    app.native("model", json!({"command": {"type": "upsert_profile", "input": input, "expected_revision": row["revision"]}}));
    let shown = app.web(Method::GET, "/api/model-profiles", Value::Null)["profiles"][0]["parameters"].clone();
    assert_eq!((&shown["seed"], &shown["stopSequences"], &shown["presencePenalty"]), (&json!(8), &Value::Null, &json!(0.5)), "{shown}");
    let body = sent("edited elsewhere");
    assert_eq!((&body["seed"], body.get("stop")), (&json!(8), None), "{body}");

    // An app that hosts the run sends the values of the conversation. What it leaves out is off.
    let host = |options: Value| {
        seen.lock().unwrap().clear();
        let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["run", "--json", "--host-request-stdin", "--db"]).arg(app._root.path().canonicalize().unwrap().join("chat.db"))
            .env("HOME", app._root.path()).current_dir(&app.suite.workspace_root)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        let mut request = json!({"prompt": "hosted", "connection_id": "tuned", "model_id": "model-a"});
        for (key, value) in options.as_object().unwrap() { request[key] = value.clone(); }
        writeln!(process.stdin.take().unwrap(), "{request}").unwrap();
        process.wait().unwrap();
        let bodies = seen.lock().unwrap();
        bodies.iter().find(|body| body["messages"].to_string().contains("hosted")).unwrap_or_else(|| panic!("{bodies:?}")).clone()
    };
    let body = host(json!({"generation_options": {"seed": 9, "frequency_penalty": 0.25}}));
    assert_eq!((&body["seed"], &body["frequency_penalty"], body.get("presence_penalty")), (&json!(9), &json!(0.25), None), "{body}");
    assert_eq!(host(json!({}))["presence_penalty"], 0.5);

    // What a phone or the Mac set for this chat counts for a message sent on the Web too.
    let profile = format!("configured:{}", row["id"].as_str().unwrap());
    let choose = |values: Value| app.native("patch_conversation_configuration", json!({
        "conversation_id": chat, "patch_json": json!({"modelOverrides": {(profile.clone()): values}}).to_string(),
    }));
    choose(json!({"temperature": 0.1, "presencePenalty": 0, "seed": {"kind": "value", "value": "21"}, "stopSequences": "DONE"}));
    let body = sent("with the values of the chat");
    assert_eq!((&body["temperature"], &body["top_p"], &body["seed"], &body["stop"], body.get("presence_penalty")),
        (&json!(0.1), &json!(0.8), &json!(21), &json!(["DONE"]), None), "{body}");
    choose(json!({"temperature": null, "presencePenalty": null, "seed": {"kind": "clear"}, "stopSequences": null}));
    assert_eq!(app.settings(&chat)["modelOverrides"][&profile]["seed"], json!({"kind": "clear"}));
    let body = sent("without them");
    assert_eq!((&body["temperature"], body.get("seed"), &body["presence_penalty"]), (&json!(0.3), None, &json!(0.5)), "{body}");
    choose(json!({"seed": null}));
    // So do the values that a Mac sends along to another computer.
    seen.lock().unwrap().clear();
    app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base).json(&json!({
        "content": "from a Mac", "stream": true, "model_intent": {"profile_id": row["id"], "tier": "balanced", "overrides": {
            "temperature": 0.6, "max_output_tokens": 7000, "generation_options": {"seed": null, "frequency_penalty": 0.2, "stop": ["HALT"]}}},
    })).send().unwrap().text().unwrap();
    let body = seen.lock().unwrap().iter().find(|body| body["messages"].to_string().contains("from a Mac")).unwrap().clone();
    assert_eq!((&body["temperature"], &body["max_completion_tokens"], body.get("seed"), &body["frequency_penalty"], &body["stop"], &body["presence_penalty"]),
        (&json!(0.6), &json!(7000), None, &json!(0.2), &json!(["HALT"]), &json!(0.5)), "{body}");

    // The model form and the test page declare the same features. What was saved last counts.
    let row = app.web(Method::GET, "/api/model-connections", Value::Null)["connections"].as_array().unwrap().iter()
        .find(|row| row["document"]["connection"]["id"] == "tuned").unwrap().clone();
    app.web(Method::POST, "/api/model-connections", json!({
        "type": "set_connection_capability_override", "connection_id": "tuned", "expected_revision": row["revision"],
        "model_id": "model-a", "protocol": "chat_completions", "capabilities": {"toolCalls": false, "samplingParameters": false}, "updated_at_ms": 1,
    }));
    let can_sample = || app.web(Method::GET, "/api/model-profiles", Value::Null)["profiles"][0]["executionCapabilities"]["samplingParameters"].clone();
    assert_eq!((can_sample(), sent("off on the test page").get("temperature")), (json!(false), None));
    save("chat_completions", Value::Null, field);
    assert_eq!(can_sample(), true);
    full(&sent("on in the form"));

    // Thinking levels: sampling only while it is off, and the three budgets of a model that counts tokens.
    save("chat_completions", json!({"control": "effort", "efforts": ["none", "high"], "defaultPreference": "high"}), json!({"samplingRequiresNoReasoning": true}));
    let body = sent("with thinking");
    assert_eq!((&body["reasoning_effort"], body.get("temperature"), body.get("seed")), (&json!("high"), None, None), "{body}");
    save("anthropic", json!({"control": "budget", "budgets": [1100, 2200, 3300], "defaultPreference": "balanced"}), json!({}));
    let body = sent("with a budget");
    assert_eq!((&body["thinking"]["budget_tokens"], &body["stop_sequences"]), (&json!(2200), &json!(["END", "FIN"])), "{body}");
    app.web(Method::PATCH, &format!("/api/chat/conversations/{chat}/runtime-state"), json!({"reasoning_effort": "high"}));
    assert_eq!(sent("with more thought")["thinking"]["budget_tokens"], 3300);
    let body = host(json!({"reasoning_selection": {"kind": "budget", "tokens": 1500}}));
    assert_eq!(body["thinking"]["budget_tokens"], 1500, "{body}");
}

/// A chat has one thinking level, whichever app chose it, and follows its model in what it did not change.
#[test]
fn real_a_chat_has_one_thinking_level_and_follows_its_model_e2e() {
    let app = App::new();
    let (address, seen) = curious_model();
    let save = |thinking: Value, temperature: f64| {
        let current = app.web(Method::GET, "/api/model-profiles", Value::Null);
        let revisions: serde_json::Map<String, Value> = current["profiles"].as_array().unwrap().iter()
            .map(|p| (p["id"].as_str().unwrap().to_owned(), p["revision"].clone())).collect();
        app.web(Method::POST, "/api/model-profiles/catalog/replace", json!({"expectedRevisions": revisions, "endpoints": [{
            "id": "tuned", "name": "Tuned", "baseURL": address, "wireProtocol": if thinking["control"] == "budget" { "anthropic" } else { "chat_completions" }, "models": [{
                "id": "draft", "modelName": "model-a", "capabilities": ["chat"], "reasoning": thinking, "parameters": {"temperature": temperature, "maxOutputTokens": 9000, "maxContextLength": 64_000},
                "executionCapabilities": {"toolCalls": false, "samplingParameters": true, "reasoning": true},
            }],
        }]}));
    };
    let levels = json!({"control": "effort", "efforts": ["low", "medium", "high"]});
    save(levels.clone(), 0.3);
    let name = || format!("configured:{}", app.profile("model-a")["id"].as_str().unwrap());
    let sent = |chat: &str, text: &str| {
        seen.lock().unwrap().clear();
        app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
            .json(&json!({"content": text, "stream": true})).send().unwrap().text().unwrap();
        let bodies = seen.lock().unwrap();
        bodies.iter().find(|body| body["messages"].to_string().contains(text)).unwrap_or_else(|| panic!("{bodies:?}")).clone()
    };
    let native = |chat: &str, values: Value| app.native("patch_conversation_configuration", json!({
        "conversation_id": chat, "patch_json": json!({"modelOverrides": {(name()): values}}).to_string(),
    }));
    let web = |chat: &str, level: Value| app.web(Method::PATCH, &format!("/api/chat/conversations/{chat}/runtime-state"), json!({"reasoning_effort": level}));
    let on_web = |chat: &str| app.web(Method::GET, &format!("/api/chat/conversations/{chat}/runtime-state"), Value::Null)["reasoning_effort"].clone();
    let on_native = |chat: &str| app.settings(chat)["modelOverrides"][name()].clone();

    let chat = app.web(Method::POST, "/api/chat/conversations", json!({"title": "Levels"}))["conversationId"].as_str().unwrap().to_owned();
    native(&chat, json!({"reasoningPreference": "high", "reasoningTier": null}));
    assert_eq!((on_web(&chat), &sent(&chat, "chosen on a phone")["reasoning_effort"]), (json!("high"), &json!("high")));
    web(&chat, json!("low"));
    assert_eq!((&on_native(&chat)["reasoningPreference"], &sent(&chat, "chosen on the Web")["reasoning_effort"]), (&json!("low"), &json!("low")));
    web(&chat, Value::Null);
    assert_eq!((&on_native(&chat)["reasoningPreference"], sent(&chat, "nobody chose").get("reasoning_effort")), (&Value::Null, None));

    // Budgets have a number on the Mac, a name on Android and a level on the Web.
    save(json!({"control": "budget", "budgets": [1100, 2200, 3300]}), 0.3);
    let declared = || serde_json::from_str::<Value>(app.profile("model-a")["source_json"].as_str().unwrap()).unwrap();
    let shown = declared();
    assert_eq!((&shown["reasoning"]["control"], &shown["reasoning"]["budgets"], &shown["executionCapabilities"]["samplingParameters"], &shown["executionCapabilities"]["toolCalls"]),
        (&json!("budget"), &json!([1100, 2200, 3300]), &json!(true), &json!(false)), "{shown}");
    web(&chat, json!("high"));
    let row = on_native(&chat);
    assert_eq!((&row["reasoningPreference"], &row["reasoningTier"]), (&json!("3300"), &json!("detailed")), "{row}");
    native(&chat, json!({"reasoningPreference": null, "reasoningTier": "concise"}));
    assert_eq!((on_web(&chat), &on_native(&chat)["reasoningPreference"]), (json!("low"), &json!("1100")));
    native(&chat, json!({"reasoningPreference": "2200", "reasoningTier": null}));
    assert_eq!((on_web(&chat), &sent(&chat, "by its tokens")["thinking"]["budget_tokens"]), (json!("medium"), &json!(2200)));
    native(&chat, json!({"reasoningPreference": null, "reasoningTier": "detailed"}));
    assert_eq!(sent(&chat, "by its name")["thinking"]["budget_tokens"], 3300);
    // What a phone declares about the model counts everywhere, not only on that phone.
    let mut row = app.profile("model-a");
    let mut source = declared();
    source["executionCapabilities"]["toolCalls"] = json!(true);
    row["source_json"] = json!(source.to_string());
    row.as_object_mut().unwrap().remove("parameters");
    app.native("model", json!({"command": {"type": "upsert_profile", "input": row, "expected_revision": row["revision"]}}));
    let on_web_page = app.web(Method::GET, "/api/model-profiles", Value::Null)["profiles"][0]["executionCapabilities"].clone();
    assert_eq!((&on_web_page["toolCalls"], &on_web_page["samplingParameters"]), (&json!(true), &json!(true)), "{on_web_page}");
    assert!(sent(&chat, "with tools now")["tools"].as_array().is_some_and(|tools| !tools.is_empty()));
    save(levels, 0.3);
    assert_eq!(declared()["executionCapabilities"]["toolCalls"], false);

    // A Bot's level is the chat's until somebody chooses another, also "the model decides".
    let bot = app.web(Method::POST, "/api/bots", json!({"name": "Thinker", "reasoning_effort": "medium"}))["bot"]["id"].as_str().unwrap().to_owned();
    let with_bot = app.native("bot_conversation_create", json!({"bot_id": bot}))["conversation_id"].as_str().unwrap().to_owned();
    assert_eq!(sent(&with_bot, "as the Bot does")["reasoning_effort"], "medium");
    native(&with_bot, json!({"temperature": 0.5, "reasoningPreference": "medium"}));
    app.web(Method::PATCH, &format!("/api/bots/{bot}"), json!({"reasoning_effort": "high"}));
    let body = sent(&with_bot, "the Bot changed");
    assert_eq!((&body["reasoning_effort"], &body["temperature"]), (&json!("high"), &json!(0.5)), "{body}");
    native(&with_bot, json!({"reasoningPreference": "automatic"}));
    assert_eq!(sent(&with_bot, "the model decides").get("reasoning_effort"), None);

    // An editor that sends every value it shows changes only what differs from the model.
    let every = |temperature: f64, output: u64| json!({
        "temperature": temperature, "topP": 0.9, "topK": null, "maxContextLength": 64_000, "maxOutputTokens": output, "presencePenalty": 0.0, "frequencyPenalty": 0.0,
        "repetitionPenalty": null, "stopSequences": "", "reasoningPreference": null, "reasoningTier": null, "seed": {"kind": "clear"},
    });
    let created = "0b7c0000-0000-4000-8000-000000000002";
    app.native("create_conversation", json!({"id": created, "title": "From a phone", "settings_json": json!({
        "modelSelectionID": name(), "modelOverrides": {(name()): every(0.3, 9000)}}).to_string()}));
    native(&chat, every(0.3, 5000));
    save(json!({"control": "effort", "efforts": ["low", "medium", "high"]}), 0.6);
    for (id, output) in [(created, 9000), (chat.as_str(), 5000)] {
        let body = sent(id, "after the model changed");
        let limit = body["max_tokens"].as_u64().or_else(|| body["max_completion_tokens"].as_u64());
        assert_eq!((&body["temperature"], body.get("top_p"), limit), (&json!(0.6), None, Some(output)), "{body}");
    }

    // Data from before: the level and all values lie where only the phone looked.
    let old = json!({"modelOverrides": {(name()): {"temperature": 0.6, "topP": 0.9, "maxOutputTokens": 9000, "reasoningPreference": "low", "seed": {"kind": "clear"}}}});
    app.store.set_kv(&format!("conv_settings:{created}"), &json!(old.to_string())).unwrap();
    app.store.delete_kv("conversation_levels_in_session").unwrap();
    // The native row did not know what the Web form declares.
    let mut row = app.store.get_module_record::<Value>("model", name().trim_start_matches("configured:")).unwrap().unwrap();
    let mut source = declared();
    source["executionCapabilities"]["samplingParameters"] = json!(false);
    source.as_object_mut().unwrap().remove("reasoning");
    row["source_json"] = json!(source.to_string());
    app.store.put_module_record("model", name().trim_start_matches("configured:"), &row).unwrap();
    app.store.delete_kv("model_declarations_shared").unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_nola")).args(["sessions", "--db"])
        .arg(app._root.path().canonicalize().unwrap().join("chat.db")).env("HOME", app._root.path()).current_dir(&app.suite.workspace_root).output().unwrap();
    assert!(app.store.get_kv("conversation_levels_in_session").unwrap().is_some(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!((on_web(created), on_native(created)), (json!("low"), json!({"reasoningPreference": "low"})));
    let shown = declared();
    assert_eq!((&shown["executionCapabilities"]["samplingParameters"], &shown["reasoning"]["efforts"]), (&json!(true), &json!(["low", "medium", "high"])), "{shown}");
}

/// What the person lets a connection receive decides what is really sent, from the next message on.
#[test]
fn real_data_tier_decides_what_a_model_receives_e2e() {
    let app = App::new();
    let (address, seen) = curious_model();
    app.models_at(&address, [64_000, 64_000]);
    let work = app.suite.workspace_root.clone();
    std::fs::write(work.join("plan.txt"), "The launch code name is Heron.").unwrap();
    std::fs::create_dir(work.join("diary")).unwrap();
    std::fs::write(work.join("diary/a.md"), "A quiet day").unwrap();
    app.web(Method::POST, "/api/data-sources", json!({
        "id": "diary", "name": "Private diary", "kind": "localFolder", "location": work.join("diary"),
        "accessPolicy": "defaultEnabled", "privacy": "local-only",
    }));
    app.web(Method::POST, "/api/data-sources/diary/index", json!({}));
    for (title, content, sensitivity) in [("Tea order", "The usual tea order is oolong", "normal"), ("Tea allergy", "The tea allergy is to chamomile", "sensitive")] {
        app.web(Method::POST, "/api/memory", json!({"title": title, "content": content, "kind": "fact", "sensitivity": sensitivity}));
    }
    let chat = app.web(Method::POST, "/api/chat/conversations", json!({"title": "Tea"}))["conversationId"].as_str().unwrap().to_owned();
    let send = |text: &str, attachments: Value| {
        seen.lock().unwrap().clear();
        let reply = app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
            .header("Accept", "text/event-stream").json(&json!({"content": text, "stream": true, "attachments": attachments})).send().unwrap().text().unwrap();
        assert!(reply.contains("All done."), "{reply}");
        seen.lock().unwrap().iter().filter(|body| body["messages"].to_string().contains(text)).cloned().collect::<Vec<_>>()
    };
    let shown = || app.web(Method::GET, "/api/security/policy", Value::Null)["data_boundary"]["connections"][0].clone();
    let choose = |tier: &str| {
        let id = shown()["id"].as_str().unwrap().to_owned();
        nola_app::security_policy::patch_security_policy(&app.store, &json!({"connection_trust_tiers": {id: tier}})).unwrap();
        assert_eq!(shown()["trust_tier"], tier);
    };

    let source = || app.web(Method::GET, "/api/security/policy", Value::Null)["data_boundary"]["data_sources"][0]["privacy"].clone();
    assert_eq!(source(), "local-only");
    // An editor that writes its own word here does not undo the choice.
    app.native("data_source", json!({"command": {"type": "update", "id": "diary", "input": {"name": "Private diary", "privacy": "local"}}}));
    assert_eq!(source(), "local-only");

    // Nobody chose: a model at an address is not one that Nola runs itself.
    assert_eq!(shown()["trust_tier"], "controlled_cloud", "{}", shown());
    let sent = json!(send("Which tea order and tea allergy do I have?", json!([]))).to_string();
    for part in ["read_file", "oolong", "Heron"] { assert!(sent.contains(part), "{part} in {sent}"); }
    for part in ["chamomile", "Private diary"] { assert!(!sent.contains(part), "{part} in {sent}"); }

    choose("local_trusted");
    let sent = json!(send("Again: which tea order and tea allergy?", json!([{"filename": "blend.txt", "text": "Mostly rooibos", "mime_type": "text/plain"}]))).to_string();
    for part in ["read_file", "oolong", "chamomile", "Private diary", "rooibos"] { assert!(sent.contains(part), "{part} in {sent}"); }

    choose("strict_isolated");
    let requests = send("Once more: which tea order and tea allergy?", json!([]));
    assert_eq!(requests.len(), 1);
    let sent = requests[0].to_string();
    assert!(requests[0].get("tools").is_none() && requests[0].get("tool_choice").is_none(), "{sent}");
    for part in ["read_file", "oolong", "chamomile", "Private diary", "Heron", "plan.txt", "blend.txt", "rooibos", work.to_str().unwrap()] { assert!(!sent.contains(part), "{part} in {sent}"); }
    let words: Vec<_> = requests[0]["messages"].as_array().unwrap().iter().filter(|row| row["role"] != "system")
        .map(|row| (row["role"].as_str().unwrap(), row["content"].as_str().unwrap())).collect();
    assert_eq!(words, [
        ("user", "Which tea order and tea allergy do I have?"), ("assistant", "All done."),
        ("user", "Again: which tea order and tea allergy?\n\n[An attachment was not sent to this model.]"), ("assistant", "All done."),
        ("user", "Once more: which tea order and tea allergy?"),
    ]);

    // What a summary keeps of the earlier work with tools does not go out either.
    let folded = app.web(Method::POST, &format!("/api/chat/conversations/{chat}/compact"), json!({}));
    assert_eq!(folded["compacted"], true, "{folded}");
    assert_eq!(app.native("context", json!({"command": {"type": "count_checkpoints", "conversation_id": chat}})), 1);
    let sent = json!(send("And now?", json!([]))).to_string();
    for part in ["plan.txt", "Heron", "rooibos", "working_state_json"] { assert!(!sent.contains(part), "{part} in {sent}"); }
    assert!(sent.contains("summary of earlier work"), "{sent}");

}

/// A client names the model and Core says what that model may read, the same for every client. A use is
/// listed once, with where it happened and whether the model runs in the cloud.
#[test]
fn real_core_decides_which_sources_reach_a_model_e2e() {
    let app = App::new();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    // Looks into the sources twice, then answers.
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
        let looked = body["messages"].as_array().map_or(0, |rows| rows.iter().rev().take_while(|row| row["role"] != "user").filter(|row| row["role"] == "tool").count());
        let (delta, end) = if body["tools"].is_array() && looked < 2 {
            (json!({"tool_calls": [{"index": 0, "id": format!("call_{looked}"), "type": "function", "function": {"name": "document_search", "arguments": "{\"query\":\"quiet\"}"}}]}), "tool_calls")
        } else { (json!({"content": "All done."}), "stop") };
        let _ = request.respond(tiny_http::Response::from_string(format!(
            "data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}),
        )).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    app.models_at(&address, [64_000, 64_000]);
    let work = app.suite.workspace_root.clone();
    for (id, name, privacy) in [("diary", "Private diary", "local-only"), ("handbook", "Handbook", "allow-cloud-context")] {
        std::fs::create_dir(work.join(id)).unwrap();
        std::fs::write(work.join(id).join("a.md"), "A quiet day").unwrap();
        app.web(Method::POST, "/api/data-sources", json!({"id": id, "name": name, "kind": "localFolder", "location": work.join(id), "accessPolicy": "defaultEnabled", "privacy": privacy}));
        app.web(Method::POST, &format!("/api/data-sources/{id}/index"), json!({}));
    }
    let chat = app.web(Method::POST, "/api/chat/conversations", json!({"title": "Days"}))["conversationId"].as_str().unwrap().to_owned();
    let allowed = |query: Value| {
        let mut command = json!({"type": "resolve_for_conversation"});
        command.as_object_mut().unwrap().extend(query.as_object().cloned().unwrap());
        let rows = app.native("data_source", json!({"command": command}));
        let mut ids: Vec<_> = rows.as_array().unwrap().iter().filter(|row| row["enabled"] == true).map(|row| row["source_id"].as_str().unwrap().to_owned()).collect();
        ids.sort();
        ids.join(" ")
    };
    let choose = |tier: &str| {
        let id = app.web(Method::GET, "/api/security/policy", Value::Null)["data_boundary"]["connections"][0]["id"].as_str().unwrap().to_owned();
        app.native("security_policy_patch", json!({"connection_trust_tiers": {id: tier}}));
    };
    let ask = |text: &str| {
        let reply = app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
            .header("Accept", "text/event-stream").json(&json!({"content": text, "stream": true})).send().unwrap().text().unwrap();
        assert!(reply.contains("All done."), "{reply}");
    };
    let uses = || {
        let web = app.web(Method::GET, "/api/data-sources/usage", Value::Null)["usageRecords"].clone();
        assert_eq!(web, app.native("data_source", json!({"command": {"type": "list_usage"}}))["items"]);
        let mut rows: Vec<_> = web.as_array().unwrap().iter()
            .map(|row| format!("{} {} {}", row["source_title"].as_str().unwrap(), row["consumer"].as_str().unwrap(), row["disclosed_to_cloud"])).collect();
        rows.sort();
        rows
    };
    let configured = format!("configured:{}", app.profile("model-a")["id"].as_str().unwrap());

    // Nobody chose a range: an address is not a model that Nola runs itself.
    for query in [json!({}), json!({"conversation_id": chat}), json!({"model": configured}), json!({"conversation_id": chat, "model": configured}),
        json!({"model": "configured:not-here"}), json!({"model": "connectedHost:"}), json!({"discloses_to_cloud": false})] {
        assert_eq!(allowed(query.clone()), "handbook", "{query}");
    }
    // A model on the device itself reads both, and so does an editor that has no model yet.
    for query in [json!({"model": "local:on-this-phone"}), json!({"conversation_id": chat, "model": "local:on-this-phone"}), json!({"any_model": true})] {
        assert_eq!(allowed(query.clone()), "diary handbook", "{query}");
    }
    ask("Which day was quiet?");
    assert_eq!(uses(), ["Handbook chat true"]);

    // The range of the connection counts for every client.
    choose("local_trusted");
    assert_eq!(allowed(json!({"conversation_id": chat, "model": configured})), "diary handbook");
    ask("And now?");
    assert_eq!(uses(), ["Handbook chat false", "Handbook chat true", "Private diary chat false"]);

    // A device that read a source tells only which one, for whom and with which model.
    let read = |fields: Value| {
        let mut command = json!({"type": "record_usage"});
        command.as_object_mut().unwrap().extend(fields.as_object().cloned().unwrap());
        app.native("data_source", json!({"command": command}));
    };
    choose("controlled_cloud");
    read(json!({"source_id": "platform:calendar", "source_title": "Calendar", "model": configured}));
    read(json!({"source_id": "platform:calendar", "source_title": "Calendar", "conversation_id": chat, "model": "local:on-this-phone"}));
    let rows = uses();
    assert!(rows.contains(&"Calendar automation true".into()) && rows.contains(&"Calendar chat false".into()), "{rows:?}");
}

/// A phone names the model and hands over its key. What the person lets that model receive counts there too.
#[test]
fn real_data_tier_counts_for_a_model_saved_on_a_phone_e2e() {
    let app = App::new();
    let (address, seen) = curious_model();
    let route = app.pocket(&address, json!({}));
    let shown = || app.native("security_policy_get", json!({}))["data_boundary"]["connections"].clone();
    let listed = shown();
    let row = listed.as_array().unwrap().iter().find(|row| row["endpoint"] == address.as_str()).unwrap_or_else(|| panic!("{listed}"));
    assert_eq!((&row["display_name"], &row["trust_tier"]), (&json!("Pocket AI"), &json!("controlled_cloud")));
    let chat = |text: &str| {
        seen.lock().unwrap().clear();
        app.phone_turn("pocket-chat", &route, text, json!({"system_prompt": "The calendar says: dentist at nine."})).unwrap();
        json!(seen.lock().unwrap().iter().filter(|body| body.to_string().contains(text)).collect::<Vec<_>>()).to_string()
    };
    assert!(chat("What is up?").contains("dentist at nine"));

    app.native("security_policy_patch", json!({"connection_trust_tiers": {row["id"].as_str().unwrap(): "strict_isolated"}}));
    let sent = chat("What else?");
    assert!(sent.contains("What else?") && sent.contains("What is up?") && !sent.contains("dentist") && !sent.contains("\"tools\""), "{sent}");
}

/// A question keeps the experts that it names. Whichever app asked, every app shows them and an edit still reaches them.
#[test]
fn real_a_question_keeps_the_experts_it_names_e2e() {
    let app = App::new();
    let (address, _) = curious_model();
    let route = app.pocket(&address, json!({}));
    let (ann, editor) = (app.native("agent_room", json!({"command": {"type": "configure_agent", "input": {
        "id": "77777777-7777-4777-8777-777777777777", "name": "Ann", "description": "Reads contracts", "availability": "active", "updated_at_ms": 1,
    }}}))["agent"].clone(), "33333333-3333-4333-8333-333333333303");
    let ann = ann["id"].as_str().unwrap_or("77777777-7777-4777-8777-777777777777").to_owned();
    let asked = |chat: &str| {
        let window = app.native("load_conversation_projection_window_v1", json!({"conversation_id": chat, "limit": 8, "content_byte_limit": 65_536}));
        window["projection"]["messages"].as_array().unwrap().iter().rfind(|m| m["role"] == "user").unwrap_or_else(|| panic!("{window}")).clone()
    };

    // A phone asks. It writes the experts into the text, one of them with the name of its own language.
    let text = "Hi @Ann, ask @研究员 what Annabel@Annabel.org and @Ann say";
    let selection = json!({"version": 1,
        "selected_experts": [{"agent_id": ann, "agent_revision": 3, "participant_id": null}, {"agent_id": editor, "agent_revision": 1}],
        "expert_mentions": {"version": 1, "segments": [{"text": "Hi "}, {"text": "@Ann", "agent_id": ann}, {"text": ", ask "}, {"text": "@研究员", "agent_id": editor}]}});
    app.phone_turn("phone-chat", &route, text, json!({"system_blocks": [{"id": "nola.main-expert-selection", "text": selection.to_string()}]})).unwrap();
    let question = asked("phone-chat");
    let pieces: Vec<_> = question["expert_mentions"]["segments"].as_array().unwrap_or_else(|| panic!("{question}")).iter()
        .map(|piece| (piece["text"].as_str().unwrap(), piece["agent_id"].as_str())).collect();
    assert_eq!(pieces, [("Hi ", None), ("@Ann", Some(&*ann)), (", ask ", None), ("@研究员", Some(editor)),
        (" what Annabel@Annabel.org and ", None), ("@Ann", Some(&*ann)), (" say", None)]);
    assert_eq!(question["expert_mentions"]["selected_experts"][0], json!({"agent_id": ann, "agent_revision": 3}));
    let on_web = app.web(Method::GET, "/api/chat/conversations/phone-chat/messages", Value::Null);
    let chips = on_web["messages"].as_array().unwrap_or_else(|| panic!("{on_web}")).iter().find(|m| m["role"] == "user").unwrap()["expertMentions"].clone();
    assert_eq!((&chips[0]["name"], &chips[1]["name"]), (&json!("Ann"), &json!("研究员")), "{chips}");

    // Nobody is named, so nothing is added.
    app.phone_turn("phone-chat", &route, "Only me and ann@example.com", Value::Null).unwrap();
    assert_eq!(asked("phone-chat")["expert_mentions"], Value::Null);
}

/// The main agent hands out a task that goes on for long. Every app sees it in the same list, can read what it
/// says, and stops it for good, also when another process runs it.
#[test]
fn real_a_running_task_is_read_and_stopped_from_any_app_e2e() {
    use std::{io::{BufRead, BufReader, Read, Write}, sync::{atomic::{AtomicUsize, Ordering}, Arc}, time::{Duration, Instant}};
    let app = App::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    let said = Arc::new(AtomicUsize::new(0));
    let counted = said.clone();
    std::thread::spawn(move || for stream in listener.incoming() {
        let (Ok(mut stream), said) = (stream, counted.clone()) else { return };
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let (mut length, mut line) = (0, String::new());
            while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") { length = value.trim().parse().unwrap(); }
                line.clear();
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            let rows = body["messages"].as_array().cloned().unwrap_or_default();
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
            let mut part = |delta: Value, end: Value| {
                write!(stream, "data: {}\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]})).is_ok() && stream.flush().is_ok()
            };
            if rows.iter().any(|row| row["role"] == "user" && row["content"].to_string().contains("Count the pebbles")) {
                for word in 0..1_500 {
                    if !part(json!({"content": format!("pebble{word} ")}), Value::Null) { return; }
                    said.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(20));
                }
                part(json!({}), json!("stop"));
            } else if rows.last().is_some_and(|row| row["role"] == "user") {
                part(json!({"tool_calls": [{"index": 0, "id": "call_1", "type": "function", "function": {"name": "spawn_agent",
                    "arguments": json!({"role": "Counter", "prompt": "Count the pebbles", "background": true}).to_string()}}]}), json!("tool_calls"));
            } else {
                part(json!({"content": "It is being counted."}), json!("stop"));
            }
        });
    });
    app.models_at(&address, [64_000, 64_000]);
    let id = app.web(Method::POST, "/api/chat/conversations", json!({"title": "Beach", "permissionProfile": "allow_all"}))["conversationId"].as_str().unwrap().to_owned();
    let root = format!("/api/chat/conversations/{id}");
    let reply = app.http.post(format!("{}{root}/messages", app.base)).header("Origin", &app.base)
        .header("Accept", "text/event-stream").json(&json!({"content": "How many?", "stream": true})).send().unwrap().text().unwrap();

    let until = Instant::now() + Duration::from_secs(20);
    while said.load(Ordering::SeqCst) < 20 {
        assert!(Instant::now() < until, "{reply}");
        std::thread::sleep(Duration::from_millis(20));
    }
    let listed = || app.native("load_session_projection", json!({"conversation_id": id, "view": "progress", "include_tasks": true, "locale": "de"}))["task_projection"].clone();
    let task = |list: &Value| list["tasks"][list["order"][0].as_str().unwrap_or_default()].clone();
    let running = task(&listed());
    assert_eq!((&running["state"], &running["status_text"], &running["tone"]), (&json!("running"), &json!("Läuft"), &json!("active")), "{running}");
    let task_id = running["id"].as_str().unwrap().to_owned();
    let child = format!("sub_{task_id}");
    assert_eq!(running["actions"], json!([
        {"id": "open", "label": "Unterhaltung öffnen", "confirm": null, "conversation_id": child},
        {"id": "cancel", "label": "Stoppen", "confirm": null},
    ]), "{running}");
    let on_web = app.web(Method::GET, &format!("{root}/tasks?locale=de"), Value::Null);
    for word in ["actions", "status_text", "tone"] { assert_eq!(on_web["tasks"][0][word], running[word], "{on_web}"); }

    // What it was asked is there for a phone at the computer and for an app on it.
    let host = app.store.get_kv("host_id").unwrap().unwrap();
    for window in [
        app.native("load_conversation_projection_window_v1", json!({"conversation_id": child, "limit": 8, "locale": "de"})),
        app.web(Method::POST, &format!("/api/chat/conversations/{child}/messages"), json!({"operation": "window", "expected_host_id": host, "limit": 8}))["result"].clone(),
    ] {
        let first = &window["projection"]["messages"][0];
        assert!(first["role"] == "user" && first["parts"].to_string().contains("Count the pebbles"), "{window}");
    }

    let stopped = app.native("orchestration_cancel", json!({"run_id": task_id}));
    assert_eq!(stopped["task"]["status"], "stopped", "{stopped}");
    std::thread::sleep(Duration::from_millis(700));
    let silent = said.load(Ordering::SeqCst);
    for _ in 0..10 {
        let now = task(&listed());
        assert_eq!((&now["state"], now["actions"].as_array().unwrap().len()), (&json!("stopped"), 1), "{now}");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(said.load(Ordering::SeqCst), silent, "the task went on after it was stopped");
    assert!(silent < 400, "{silent}");
}

/// A phone only names the model. Its address, its limits, its sampling and how much it thinks come from Core, as do the
/// choices of the chat. The level that is set for a model is the same on every page that shows it.
#[test]
fn real_a_phone_names_its_model_and_core_knows_the_rest_e2e() {
    use std::io::Write;
    let app = App::new();
    let (address, seen) = curious_model();
    let values = json!({"temperature": 0.3, "topP": 0.8, "topK": 20, "maxOutputTokens": 900, "maxContextLength": 64_000, "presencePenalty": 0.5,
        "frequencyPenalty": 0.25, "seed": 7, "stopSequences": "END\nFIN"});
    let route = app.pocket(&address, values.clone());
    let sent = |route: &Value, text: &str| {
        seen.lock().unwrap().clear();
        app.phone_turn("trip", route, text, Value::Null).unwrap();
        let bodies = seen.lock().unwrap();
        bodies.iter().find(|body| body["messages"].to_string().contains(text)).unwrap_or_else(|| panic!("{bodies:?}")).clone()
    };
    let body = sent(&route, "as it was saved");
    assert_eq!((&body["model"], &body["temperature"], &body["top_p"], &body["top_k"], &body["seed"], &body["stop"]),
        (&json!("pocket-model"), &json!(0.3), &json!(0.8), &json!(20), &json!(7), &json!(["END", "FIN"])), "{body}");
    assert_eq!((&body["presence_penalty"], &body["frequency_penalty"], body.get("reasoning_effort")), (&json!(0.5), &json!(0.25), None), "{body}");
    assert!(body["max_tokens"] == 900 || body["max_completion_tokens"] == 900, "{body}");

    // What the person chose for this chat, and only there.
    app.native("patch_conversation_configuration", json!({"conversation_id": "trip", "patch_json": json!({"modelOverrides": {
        "configured:pocket": {"temperature": 0.9, "seed": {"kind": "clear"}, "reasoningPreference": "high"}}}).to_string()}));
    let body = sent(&route, "as this chat wants it");
    assert_eq!((&body["temperature"], body.get("seed"), &body["top_p"], &body["reasoning_effort"]), (&json!(0.9), None, &json!(0.8), &json!("high")), "{body}");
    seen.lock().unwrap().clear();
    app.phone_turn("other", &route, "Another chat", Value::Null).unwrap();
    let first = || seen.lock().unwrap()[0].clone();
    assert_eq!((&first()["seed"], first().get("reasoning_effort")), (&json!(7), None));

    // The level of the model itself. A test of the model in its settings uses the same values.
    let mut thinking = values.clone();
    thinking["reasoningPreference"] = json!("low");
    thinking["customSystemPrompt"] = json!("Answer like a sailor.");
    let newer = app.pocket(&address, thinking);
    seen.lock().unwrap().clear();
    app.phone_turn("other", &newer, "Think a little", Value::Null).unwrap();
    assert_eq!(first()["reasoning_effort"], "low");
    seen.lock().unwrap().clear();
    let mut test = newer.clone();
    test["question"] = json!("Are you there?");
    let ask = || {
        seen.lock().unwrap().clear();
        let stream = nola_app::model_test::ModelTest::start(&test, &app.store).map_err(|e| panic!("{e}")).unwrap();
        loop {
            let event = stream.poll(5_000);
            if matches!(event["kind"].as_str(), Some("completed" | "error" | "eof")) { return (event, first()); }
        }
    };
    let (event, body) = ask();
    assert!(event["kind"] == "completed" && !event["content"].as_str().unwrap().is_empty(), "{event}");
    assert_eq!((&body["seed"], &body["reasoning_effort"], &body["tool_choice"]), (&json!(7), &json!("low"), &json!("none")), "{body}");
    let told = body["messages"].to_string();
    assert!(told.contains("Are you there?") && told.contains("Answer like a sailor."), "{told}");
    // A model that may only receive the text of a chat hears nothing else in a test either.
    let connections = app.native("security_policy_get", json!({}))["data_boundary"]["connections"].clone();
    let row = connections.as_array().unwrap().iter().find(|row| row["endpoint"] == address.as_str()).unwrap_or_else(|| panic!("{connections}"));
    let trust = |tier: &str| app.native("security_policy_patch", json!({"connection_trust_tiers": {row["id"].as_str().unwrap(): tier}}));
    trust("strict_isolated");
    let (_, body) = ask();
    assert!(body["messages"].to_string().contains("Are you there?") && !body.to_string().contains("sailor") && body.get("tools").is_none(), "{body}");
    trust(row["trust_tier"].as_str().unwrap());

    // An app on the computer itself names the model the same way.
    let hosted = |route: &Value, text: &str| {
        seen.lock().unwrap().clear();
        let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["run", "--json", "--host-request-stdin", "--session", "trip", "--db"]).arg(app._root.path().canonicalize().unwrap().join("chat.db"))
            .env("HOME", app._root.path()).current_dir(&app.suite.workspace_root)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
        writeln!(process.stdin.take().unwrap(), "{}", json!({"prompt": text, "locale": "en", "submission_id": nola_types::new_id(), "assistant_message_id": nola_types::new_id(),
            "model_profile_id": route["profile_id"], "model_profile_revision": route["profile_revision"], "api_key": route["api_key"]})).unwrap();
        let output = String::from_utf8(process.wait_with_output().unwrap().stdout).unwrap();
        (seen.lock().unwrap().iter().find(|body| body["messages"].to_string().contains(text)).cloned(), output)
    };
    let (body, output) = hosted(&newer, "from the app of this computer");
    let body = body.unwrap_or_else(|| panic!("{output}"));
    assert_eq!((&body["temperature"], body.get("seed"), &body["top_p"], &body["stop"], &body["reasoning_effort"]),
        (&json!(0.9), None, &json!(0.8), &json!(["END", "FIN"]), &json!("high")), "{body}");
    let (body, output) = hosted(&route, "with the old version");
    assert!(body.is_none() && output.contains("submission_rejected") && output.contains("changed just now"), "{output}");

    // The phone read its key for an earlier version of the model, which may have had another address.
    let refused = app.phone_turn("trip", &route, "Too late", Value::Null).unwrap_err();
    assert!(refused.contains("changed just now"), "{refused}");
    let refused = app.phone_turn("trip", &json!({"profile_id": "gone", "api_key": "k"}), "Nobody", Value::Null).unwrap_err();
    assert!(!refused.contains("model_not_configured") && !refused.is_empty(), "{refused}");

    // A model with a Core connection: a native page and the Web form show and change one level.
    app.models_at(&address, [64_000, 64_000]);
    let shared = || app.profile("model-a");
    let on_web = || app.web(Method::GET, "/api/model-profiles", Value::Null)["profiles"].as_array().unwrap().iter()
        .find(|row| row["modelName"] == "model-a").unwrap()["reasoning"].clone();
    let on_native = || serde_json::from_str::<Value>(shared()["parameters_json"].as_str().unwrap()).unwrap()["reasoningPreference"].clone();
    let save = |thinking: Value| {
        let current = app.web(Method::GET, "/api/model-profiles", Value::Null);
        let revisions: serde_json::Map<String, Value> = current["profiles"].as_array().unwrap().iter()
            .map(|p| (p["id"].as_str().unwrap().to_owned(), p["revision"].clone())).collect();
        app.web(Method::POST, "/api/model-profiles/catalog/replace", json!({"expectedRevisions": revisions, "endpoints": [{
            "id": "shared", "name": "Shared", "baseURL": address, "wireProtocol": "chat_completions",
            "models": [{"id": "draft-a", "modelName": "model-a", "capabilities": ["chat"], "parameters": {"maxContextLength": 64_000},
                "executionCapabilities": {"toolCalls": true, "samplingParameters": true, "reasoning": true}, "reasoning": thinking}],
        }]}));
    };
    let levels = json!(["low", "medium", "high"]);
    save(json!({"control": "effort", "efforts": levels, "defaultPreference": "low"}));
    assert_eq!((on_native(), &on_web()["defaultPreference"]), (json!("low"), &json!("low")));
    let edit = |level: Value| {
        let row = shared();
        let mut parameters: Value = serde_json::from_str(row["parameters_json"].as_str().unwrap()).unwrap();
        parameters["reasoningPreference"] = level;
        let mut input = row.clone();
        input["parameters_json"] = json!(parameters.to_string());
        input.as_object_mut().unwrap().remove("parameters");
        app.native("model", json!({"command": {"type": "upsert_profile", "input": input, "expected_revision": row["revision"]}}));
    };
    edit(json!("high"));
    assert_eq!((on_native(), &on_web()["defaultPreference"]), (json!("high"), &json!("high")));
    let row = shared();
    let body = sent(&json!({"profile_id": row["id"], "profile_revision": row["revision"]}), "through its connection");
    assert_eq!((&body["model"], &body["reasoning_effort"]), (&json!("model-a"), &json!("high")), "{body}");
    edit(json!("automatic"));
    assert_eq!((on_native(), &on_web()["defaultPreference"]), (Value::Null, &Value::Null));
    // A model whose form says "automatic" gets a level from a native page.
    save(json!({"control": "automatic", "efforts": levels}));
    edit(json!("medium"));
    assert_eq!((&on_web()["control"], &on_web()["defaultPreference"]), (&json!("effort"), &json!("medium")));
    // Earlier versions kept the level of a native page where only that client looked.
    save(json!({"control": "effort", "efforts": levels}));
    let id = shared()["id"].as_str().unwrap().to_owned();
    let mut old: Value = app.store.get_module_record("model", &id).unwrap().unwrap();
    old["parameters_json"] = json!(json!({"reasoningPreference": "high"}).to_string());
    app.store.put_module_record("model", &id, &old).unwrap();
    app.store.set_kv("model_parameters_in_catalog", &json!(2)).unwrap();
    assert_eq!(on_native(), "high");
    assert_eq!(on_web()["defaultPreference"], "high");
}

/// What the permissions page shows for a type of tool is what happens when a model uses one.
#[test]
fn real_tool_type_settings_do_what_they_say_e2e() {
    let app = App::new();
    let shown = || app.web(Method::GET, "/api/security/policy", Value::Null)["tool_policy"].clone();
    // Starts a turn whose model uses `tool` once. The answer to a question is always no.
    let asks = |profile: &str, tool: &str, arguments: Value| {
        let pump = nola_app::core_agent_turn::CoreAgentTurnPump::start(
            app.store.clone(), app.suite.clone(), app.suite.workspace_root.clone(), &json!({
                "conversation_id": nola_types::new_id(), "route": {"mode": "local_host", "model": "device"},
                "prompt": "Go on", "permission_profile": profile, "resume": false,
            })).unwrap();
        let (mut called, mut asked) = (false, false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            assert!(std::time::Instant::now() < deadline, "{tool} stalled");
            let event = pump.poll(100);
            let request = &event["request_id"];
            match event["kind"].as_str().unwrap() {
                "local_model_request" => {
                    let reply = if called { json!({"request_id": request, "kind": "completed", "content": "Done"}) } else {
                        json!({"request_id": request, "kind": "completed", "tool_calls": [{"id": nola_types::new_id(), "name": tool, "arguments": arguments}]})
                    };
                    called = true;
                    assert_eq!(pump.respond(&reply)["ok"], true);
                }
                "approval_request" => {
                    asked = true;
                    assert_eq!(pump.respond(&json!({"request_id": request, "decision": "deny"}))["ok"], true, "{event}");
                }
                "turn_completed" | "turn_failed" | "eof" => { assert!(called, "{event}"); return asked; }
                _ => {}
            }
        }
    };
    let page = || json!({"url": "http://127.0.0.1:9/"});
    let set = |domain: &str, choice: &str| nola_app::security_policy::patch_security_policy(&app.store, &json!({"domain_policies": {domain: choice}}));

    // Earlier versions saved "ask" for types nobody had chosen, and never asked.
    app.store.set_kv("security_policy_v1", &json!({"domain_policies": {
        "files": "ask", "shell": "ask", "network": "allow", "mcp": "ask", "browser_desktop": "ask", "external_agents": "ask",
    }, "explicit_domains": ["shell"]})).unwrap();
    assert_eq!(shown()["domain_policies"], json!({
        "files": "allow", "shell": "ask", "network": "allow", "mcp": "allow", "browser_desktop": "allow", "external_agents": "allow",
    }));
    assert!(asks("workspace_auto", "bash", json!({"command": "touch made.txt"})));
    assert!(!asks("workspace_auto", "bash", json!({"command": "pwd"})));
    assert!(!asks("workspace_auto", "write_file", json!({"path": "note.txt", "content": "a"})));

    assert!(!asks("workspace_auto", "web_fetch", page()));
    set("network", "ask").unwrap();
    assert!(asks("workspace_auto", "web_fetch", page()));
    assert!(!asks("allow_all", "web_fetch", page()));
    set("network", "allow").unwrap();
    assert!(!asks("workspace_auto", "web_fetch", page()));

    // An external agent asks on its own, so that choice is not offered and not taken.
    assert_eq!(shown()["domain_choices"]["external_agents"], json!(["allow", "deny"]));
    assert_eq!(shown()["domain_choices"]["network"], json!(["allow", "ask", "deny"]));
    assert!(set("external_agents", "ask").is_err());
    set("external_agents", "deny").unwrap();
    assert_eq!(shown()["domain_policies"]["external_agents"], "deny");
}

/// A goal, a room and a chat app start work with nobody watching. They keep to the settings too.
#[test]
fn real_unattended_work_follows_the_settings_e2e() {
    use nola_modules::{goal_worker::GoalWorker, im_gateway::run_im_agent_turn, tool_policy::unattended, RoomRuntime};
    let app = App::new();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let kept = seen.clone();
    // Makes the file it is asked for, then says it is done.
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
        let last = body["messages"].as_array().and_then(|rows| rows.last()).cloned().unwrap_or_default();
        let words = last["content"].as_str().map_or_else(|| last["content"].to_string(), str::to_owned);
        let file = words.split_whitespace().find(|word| word.ends_with(".txt")).filter(|_| last["role"] == "user").map(str::to_owned);
        let (message, reason) = match file {
            Some(path) => (json!({"role": "assistant", "content": "", "tool_calls": [{"id": "call_1", "type": "function",
                "function": {"name": "write_file", "arguments": json!({"path": path, "content": "tea"}).to_string()}}]}), "tool_calls"),
            None => (json!({"role": "assistant", "content": "All done."}), "stop"),
        };
        kept.lock().unwrap().push(body);
        let _ = request.respond(tiny_http::Response::from_string(json!({"choices": [{"index": 0, "message": message, "finish_reason": reason}]}).to_string())
            .with_header("Content-Type: application/json".parse::<tiny_http::Header>().unwrap()));
    });
    let work = app.suite.workspace_root.clone();
    let caller = || std::sync::Arc::new(nola_app::config::http_model_caller(30).unwrap());
    let route = nola_types::ModelRouteConfig {
        data_tier: None, generation: Default::default(), connection_id: "shared".into(), endpoint: address, protocol: nola_types::ModelProtocol::OpenAiChat, model: "model-a".into(),
        api_key: String::new(), context_window: 32_768, compact_threshold_tokens: None, max_output_tokens: None, temperature: None, top_p: None, top_k: None,
        capabilities: Default::default(), reasoning_effort: None, prompt_cache_key: None, headers: Default::default(),
    };
    app.web(Method::POST, "/api/memory", json!({"title": "Tea order", "content": "The usual tea order is oolong", "kind": "fact"}));
    app.store.put_module_record("expert_peer", "host", &json!({"id": "host", "name": "Host", "role": "host", "system_prompt": "", "model_override": null,
        "allowed_tools": [], "availability": "active", "updated_at_ms": 1})).unwrap();
    let channel = nola_types::MessagingChannel { id: "chat".into(), kind: "feishu".into(), name: "Chat".into(), endpoint: String::new(), enabled: true, updated_at_ms: 1 };
    // What each of them made, and whether it was reminded of the usual order.
    let run = |round: &str| ["goal", "room", "chat"].map(|who| {
        let (name, id) = (format!("{who}-{round}.txt"), format!("{who}-{round}"));
        let ask = format!("Note the usual tea order in {name} please");
        let policy = unattended(&app.store, &work, None);
        seen.lock().unwrap().clear();
        match who {
            "goal" => {
                app.store.put_module_record("goal", &id, &json!({"id": id, "title": "Tea", "objective": ask, "workspace_root": work, "status": "pending",
                    "created_at_ms": 1, "updated_at_ms": 1})).unwrap();
                GoalWorker::execute_goal(&app.suite, caller(), route.clone(), policy, &id, 6, Default::default()).unwrap();
            }
            "room" => {
                app.store.put_module_record("agent_room", &id, &json!({"id": id, "name": "Tea", "workspace_root": work, "participant_expert_ids": ["host"],
                    "session_id": id, "created_at_ms": 1, "updated_at_ms": 1})).unwrap();
                RoomRuntime::send_message(&app.suite, caller(), route.clone(), policy, &id, &ask).unwrap();
            }
            _ => { run_im_agent_turn(&app.store, caller(), route.clone(), &work, &channel, &id, "u1", &ask, |_| {}).unwrap(); }
        }
        assert!(!seen.lock().unwrap().is_empty(), "{id} asked no model");
        (work.join(name).exists(), json!(*seen.lock().unwrap()).to_string().contains("oolong"))
    });
    assert_eq!(run("before"), [(true, true); 3]);
    app.web(Method::POST, "/api/security/policy", json!({"domain_policies": {"files": "deny"}, "auto_recall_memory_default": false}));
    assert_eq!(run("after"), [(false, false); 3]);
}

/// One conversation without an id would keep the clients from reading the whole list.
#[test]
fn real_request_that_lost_the_id_makes_no_conversation() {
    let app = App::new();
    app.models([64_000, 64_000]);
    let lost = app.http.post(format!("{}/api/chat/conversations//messages", app.base)).header("Origin", &app.base).json(&json!({"content": "hello"})).send().unwrap();
    assert_eq!(lost.status(), 404);
    assert_eq!(app.web(Method::GET, "/api/chat/conversations", Value::Null)["conversations"], json!([]));
    let nameless = nola_types::Session { id: " ".into(), title: String::new(), workspace_root: String::new(), model_connection: None, model_id: None, created_at_ms: 0, updated_at_ms: 0 };
    assert!(app.store.upsert_session(&nameless).is_err());
}

/// A phone runs a scheduled task as a turn of its own. Core ties the two together, so the run has a result,
/// can be stopped from any screen, asks nobody a question, and never stays "running" after the app was closed.
#[test]
fn real_phone_scheduled_task_has_a_result_e2e() {
    let app = App::new();
    let turn = |fields: Value| {
        let mut request = json!({"route": {"mode": "local_host", "model": "device"}, "prompt": "Sum up the week", "mobile_safe_builtins": true});
        request.as_object_mut().unwrap().extend(fields.as_object().cloned().unwrap());
        nola_app::core_agent_turn::CoreAgentTurnPump::start(app.store.clone(), app.suite.clone(), app.suite.workspace_root.clone(), &request).unwrap()
    };
    let next = |pump: &nola_app::core_agent_turn::CoreAgentTurnPump, kinds: &[&str]| loop {
        let event = pump.poll(5_000);
        assert!(event["kind"].is_string() && event["kind"] != "idle", "{event}");
        if kinds.contains(&event["kind"].as_str().unwrap()) { return event; }
    };
    let run = |command: Value| app.native("automation", json!({"command": {"type": "run", "command": command}}));
    let row = |id: &str| run(json!({"type": "load", "run_id": id}));
    let observed = |id: &str| app.native("observe_automation_execution", json!({"occurrence_id": id}));
    let result = |id: &str| app.native("reconcile_automation_execution", json!({"occurrence_id": id}));
    app.native("automation", json!({"command": {"type": "definition", "command": {"type": "create", "input": {
        "id": "weekly", "name": "Weekly", "schedule": "30 1 * * 1", "prompt": "Sum up the week", "workspace_root": "/", "enabled": true,
        "approvedCapabilities": ["files"], "authorizationApproved": true,
    }}}}));
    // What the phone's scheduler does before a turn: queue this occurrence, claim it, and ask for its identity.
    let claim = |id: &str| {
        let queued = run(json!({"type": "enqueue", "input": {"id": id, "automation_id": "weekly", "occurrence_key": id, "trigger": "schedule"}}));
        assert_eq!(run(json!({"type": "claim", "input": {"run_id": id, "worker_id": "phone", "lease_token": "secret"}})), true);
        let identity = observed(id)["identity"].clone();
        json!({
            "conversation_id": identity["conversation_id"], "run_id": identity["submission_id"],
            "user_message_id": identity["user_message_id"], "assistant_message_id": identity["assistant_message_id"],
            "automation_lease": {"occurrence_id": id, "definition_revision": queued["definition_revision"], "worker_id": "phone", "lease_token": "secret"},
        })
    };

    let first = claim("monday");
    let chat = first["conversation_id"].as_str().unwrap().to_owned();
    let pump = turn(first.clone());
    let asked = next(&pump, &["local_model_request"]);
    assert_eq!(observed("monday")["phase"], "admitted");
    // Every page that lists the task sees that it runs, and where.
    let task = || app.native("automation", json!({"locale": "en", "command": {"type": "definition", "command": {"type": "list"}}}))["items"][0].clone();
    let last = || task()["view"]["latestResult"].clone();
    assert_eq!((&last()["statusText"], &last()["conversationId"]), (&json!("Running"), &json!(chat)));
    // One row for each run of this task.
    let history = || app.native("list_activity", json!({"automation_id": "weekly", "locale": "en"}))["entries"].clone();
    let active = app.native("active_run", json!({"conversation_id": chat}));
    assert_eq!((&active["run_id"], &active["assistant_message_id"]), (&first["run_id"], &first["assistant_message_id"]));
    let window = app.native("load_conversation_projection_window_v1", json!({"conversation_id": chat, "limit": 8, "content_byte_limit": 4096}));
    assert_eq!(window["projection"]["active_run"]["run_id"], first["run_id"], "{window}");
    // Nobody is there to answer, so a step that needs a yes is refused at once.
    pump.respond(&json!({"request_id": asked["request_id"], "kind": "completed", "tool_calls": [
        {"id": "ask", "name": "request_user_input", "arguments": {"question": "Which week?"}},
    ]}));
    let again = next(&pump, &["local_model_request", "approval_request", "user_question"]);
    assert_eq!(again["kind"], "local_model_request", "{again}");
    pump.respond(&json!({"request_id": again["request_id"], "kind": "completed", "content": "Three changes were merged."}));
    assert_eq!(next(&pump, &["turn_completed", "turn_failed"])["status"], "completed");
    assert_eq!(app.native("active_run", json!({"conversation_id": chat})), Value::Null);
    // The run ended with its turn. Nobody has to ask for that.
    assert_eq!((&row("monday")["status"], &last()["statusText"]), (&json!("completed"), &json!("Completed")));
    let receipt = result("monday");
    assert_eq!(receipt["terminal"]["result"]["value"]["kind"], "answered", "{receipt}");
    // The result is told once, however often the phone asks for it.
    result("monday");
    let told = || app.native("notifications_take", json!({"since_ms": 0, "locale": "en"}));
    assert_eq!((told()["unread_count"].clone(), &told()["alerts"][0]["body"]), (json!(1), &json!("Automation \"Weekly\" completed.")), "{}", told());
    assert_eq!((&row("monday")["status"], &row("monday")["lease_token"]), (&json!("completed"), &Value::Null));
    assert_eq!((&last()["statusText"], &last()["previewText"], &last()["conversationId"]), (&json!("Completed"), &json!("Three changes were merged."), &json!(chat)));
    let rows = app.native("list_activity", json!({"locale": "en"}))["entries"].clone();
    let about = rows.as_array().unwrap().iter().filter(|row| row["conversation_id"] == chat).collect::<Vec<_>>();
    assert_eq!((about.len(), &about[0]["section"], &about[0]["summary"]), (1, &json!("outcome"), &json!("Three changes were merged.")), "{rows:#}");
    assert_eq!(about[0]["actions"][1]["command"]["type"], "notifications_mark_read");
    // The same claim cannot start a second turn.
    let repeat = turn(json!({"conversation_id": "elsewhere", "automation_lease": first["automation_lease"]}));
    assert_eq!(next(&repeat, &["turn_completed", "turn_failed"])["kind"], "turn_failed");

    // Another screen of the app stops it, with only what Core told about the running turn.
    let second = claim("tuesday");
    let chat = second["conversation_id"].as_str().unwrap().to_owned();
    let pump = turn(second.clone());
    next(&pump, &["local_model_request"]);
    let active = app.native("active_run", json!({"conversation_id": chat}));
    let stop = json!({"input": {
        "conversation_id": chat, "expected_run_id": active["run_id"], "assistant_message_id": active["assistant_message_id"], "cancellation_id": "stop",
    }});
    assert_eq!(app.native("request_run_cancellation", stop.clone())["disposition"], "cancellation_committed");
    assert_eq!(next(&pump, &["turn_completed", "turn_failed"])["cancelled"], true);
    assert_eq!(result("tuesday")["terminal"]["result"]["value"]["kind"], "cancelled");
    assert_eq!(row("tuesday")["status"], "cancelled");
    // Stopped by the person, and a source without news: both are in the history, and neither is a failure.
    let news = claim("news");
    assert_eq!(app.native("observe_automation_worker", json!({"lease": news["automation_lease"], "observation": {"kind": "skipped"}})), true);
    let words = history().as_array().unwrap().iter().map(|row| row["status_text"].as_str().unwrap().to_owned()).collect::<std::collections::BTreeSet<_>>();
    assert_eq!(words.into_iter().collect::<Vec<_>>(), ["Completed", "Nothing new", "Stopped"]);
    assert_eq!((last()["statusText"].clone(), told()["unread_count"].clone()), (json!("Nothing new"), json!(1)));
    assert_eq!(app.native("request_run_cancellation", stop)["disposition"], "already_terminal");

    // The app was closed after the claim and before the turn. The late worker gets nothing, and the run is claimed again.
    let late = claim("thursday");
    let claimed = |token: &str| run(json!({"type": "claim", "input": {"run_id": "thursday", "worker_id": "phone", "lease_token": token}}));
    assert_eq!(claimed("other"), false);
    let mut record = row("thursday");
    record["lease_until_ms"] = json!(nola_types::now_ms() - 1);
    app.store.put_module_record("automation_run", "thursday", &record).unwrap();
    let pump = turn(late.clone());
    assert_eq!(next(&pump, &["turn_completed", "turn_failed", "local_model_request"])["kind"], "turn_failed");
    assert_eq!(claimed("other"), true);

    // The system closed the app in the middle of the run. The next start closes the run.
    let third = claim("wednesday");
    let chat = third["conversation_id"].as_str().unwrap().to_owned();
    let pump = turn(third.clone());
    next(&pump, &["local_model_request"]);
    let checkpoint = format!("embedded_turn:{chat}");
    let mut left = app.store.get_kv(&checkpoint).unwrap().unwrap();
    let running = row("wednesday");
    app.native("request_run_cancellation", json!({"input": {
        "conversation_id": chat, "expected_run_id": third["run_id"], "assistant_message_id": third["assistant_message_id"], "cancellation_id": "end",
    }}));
    next(&pump, &["turn_completed", "turn_failed"]);
    drop(pump);
    // Put the Store back to how a killed process leaves it.
    for key in [format!("run_terminal_seal:{chat}:{}", third["run_id"].as_str().unwrap()), format!("run_terminal:{}", third["run_id"].as_str().unwrap())] {
        app.store.delete_kv(&key).unwrap();
    }
    let mut state = app.store.get_kv("automation_exec_state:wednesday").unwrap().unwrap();
    (state["terminal"], state["receipt"]) = (Value::Null, Value::Null);
    app.store.set_kv("automation_exec_state:wednesday", &state).unwrap();
    app.store.put_module_record("automation_run", "wednesday", &running).unwrap();
    app.native("notifications_mark_read", json!({"conversation_id": chat}));
    // Another run was claimed this morning and never began. One whose claim has just run out can still be taken up.
    for (id, ago) in [("saturday", 7_200_000), ("sunday", 1_000)] {
        claim(id);
        let mut record = row(id);
        record["lease_until_ms"] = json!(nola_types::now_ms() - ago);
        app.store.put_module_record("automation_run", id, &record).unwrap();
    }
    left["host_worker_pid"] = json!(i32::MAX - 1);
    app.store.set_kv(&checkpoint, &left).unwrap();
    assert_eq!(result("wednesday"), Value::Null);
    let path = app.suite.user_home.as_ref().unwrap().join("chat.db");
    let path = path.to_str().unwrap();
    let opened = unsafe { nola_app::ffi::nola_core_application_open(path.as_ptr(), path.len()) };
    assert!(!opened.is_null());
    unsafe { nola_app::ffi::nola_core_application_free(opened) };
    assert_eq!(row("wednesday")["status"], "failed");
    assert_eq!((&row("saturday")["status"], &row("sunday")["status"]), (&json!("launch_failed"), &json!("running")));
    assert_eq!(result("wednesday")["terminal"]["result"]["value"]["kind"], "incomplete");
    let news = told();
    let failed = news["alerts"].as_array().unwrap().iter().find(|n| n["kind"] == "automation_failed").unwrap_or_else(|| panic!("{news:#}"));
    assert!(news["unread_count"] == 2 && failed["body"].as_str().unwrap().starts_with("Automation \"Weekly\" failed: "), "{news:#}");
    assert_eq!(row("wednesday")["status"], "failed");
    // It asks for the person until the notice is read, and says why in their language. One notice tells of both runs.
    let latest = |locale: &str| app.native("list_activity", json!({"automation_id": "weekly", "locale": locale}))["entries"].as_array().unwrap().iter()
        .find(|row| row["run_id"] == "saturday").cloned().unwrap();
    assert_eq!((&latest("zh-Hans")["section"], &latest("zh-Hans")["status_text"]), (&json!("attention"), &json!("未完成")));
    assert_eq!(latest("zh-Hans")["summary"], "Nola 在回复完成前关闭了。");
    app.native("notifications_mark_read", json!({"all": true}));
    assert_eq!((&latest("en")["section"], &latest("en")["status_text"]), (&json!("outcome"), &json!("Incomplete")));

    // A task for one time is done after it ran on the phone, also when it could not begin.
    app.native("automation", json!({"command": {"type": "definition", "command": {"type": "create", "input": {
        "id": "once", "name": "Once", "one_shot": true, "run_at_ms": nola_types::now_ms() - 1, "prompt": "Remind me", "workspace_root": "/", "enabled": true,
        "approvedCapabilities": ["files"], "authorizationApproved": true,
    }}}}));
    run(json!({"type": "enqueue", "input": {"id": "once-1", "automation_id": "once", "occurrence_key": "once-1", "trigger": "schedule"}}));
    assert_eq!(run(json!({"type": "claim", "input": {"run_id": "once-1", "worker_id": "phone", "lease_token": "secret"}})), true);
    app.native("observe_automation_worker", json!({"lease": {"occurrence_id": "once-1", "worker_id": "phone", "lease_token": "secret"},
        "observation": {"kind": "launch_failed", "detail": "no model is set up for this task"}}));
    let once = app.native("automation", json!({"locale": "zh-Hans", "command": {"type": "definition", "command": {"type": "list"}}}))["items"].as_array().unwrap().iter()
        .find(|item| item["id"] == "once").cloned().unwrap();
    assert_eq!((&once["view"]["enabled"], &once["view"]["latestResult"]["previewText"]), (&json!(false), &json!("这个任务还没有可用的模型。")), "{once:#}");
    // Switched on again it would run at once, at a time that nobody asked for. With a new time it waits for that.
    let task = |command: Value| nola_app::daemon::dispatch_command(&app.store, &app.suite, "automation", &json!({"locale": "zh-Hans", "command": {"type": "definition", "command": command}}));
    assert_eq!(task(json!({"type": "resume", "id": "once"})).unwrap_err(), ("schedule_in_past", "这个任务的时间已经过了，请重新选择时间。".into()));
    let again = task(json!({"type": "update", "id": "once", "record": {"enabled": true, "run_at_ms": nola_types::now_ms() + 60_000}})).unwrap();
    assert_eq!(again["enabled"], true, "{again:#}");
    // An editor that was open meanwhile does not write over it, and the reader learns why.
    assert_eq!(task(json!({"type": "update_if_revision", "id": "once", "expected_revision": 1, "record": {"name": "Old"}})).unwrap_err(),
        ("revision_conflict", "这个任务已在别处修改，请关闭后重新打开。".into()));
}

/// The iPhone app once kept when to run inside a data source. Its library opens with tasks of their own, which the
/// phone runs at their time or when it wakes late, and which read only the source that was chosen for them.
#[test]
fn real_phone_schedules_become_tasks_e2e() {
    let app = App::new();
    let (daily, paused, plain, gone) = ("11111111-1111-4111-8111-11111111111A", "22222222-2222-4222-8222-22222222222B", "33333333-3333-4333-8333-33333333333C", "44444444-4444-4444-8444-44444444444D");
    let source = |id: &str, name: &str, enabled: bool, schedule: Value| {
        let mut saved = json!({"id": id, "url": "https://example.com/feed"});
        saved.as_object_mut().unwrap().extend(schedule.as_object().cloned().unwrap());
        let step = |command: Value| app.native("data_source", json!({"command": command}));
        step(json!({"type": "create_draft", "input": {
            "id": id, "name": name, "kind": "http", "access_policy": "conversation_opt_in",
            "configuration": {"connector_id": "ios.url-fetcher", "location_kind": "http_url", "location": "https://example.com/feed",
                "parameters": {"metadataJSON": json!({"owner": "ios.url_fetcher", "source": saved}).to_string()}, "secret_references": []},
        }}));
        let token = step(json!({"type": "request_validation", "id": id}))["validation"]["validation_token"].clone();
        step(json!({"type": "record_validation", "id": id, "validation_token": token, "result": {"status": "succeeded", "contract": {}}}));
        step(json!({"type": "set_default_enabled", "id": id, "enabled": enabled}));
    };
    source(daily, "News", true, json!({"scheduleFrequency": "daily", "scheduledTimeISO": "07:30", "userPrompt": "What is new?", "preferredModel": "small"}));
    source(paused, "Papers", false, json!({"scheduleFrequency": "weekly", "scheduledTimeISO": "08:00", "scheduledWeekday": 2}));
    source(plain, "Blog", true, json!({}));
    // The old app wrote a task when it ran one, also for a schedule that is no more.
    let definition = |command: Value| app.native("automation", json!({"command": {"type": "definition", "command": command}}));
    for id in [daily, gone] {
        definition(json!({"type": "upsert", "input": {"id": id, "name": "Old", "schedule_format": "ios.scheduled_url_report", "enabled": true,
            "execution_spec": {"kind": "agent", "spec": {"prompt": "Old", "context_refs": []}}}}));
    }
    // Android kept its schedule in a text that only it could read.
    let android = |id: &str, kept: Value| definition(json!({"type": "upsert", "input": {"id": id, "name": id, "schedule_format": "nola.android.scheduled_action.v1", "enabled": true,
        "metadata_json": kept.to_string(), "execution_spec": {"kind": "agent", "spec": {"prompt": "Look it up", "context_refs": [],
            "execution_scope": {"kind": "device_local", "host_id": "android-device:1"}}}}}));
    android("sunday", json!({"url": "", "format": "agent", "frequency": "weekly", "scheduled_time": "18:05", "weekday": 7, "timezone": "Asia/Tokyo"}));
    android("gone-by", json!({"url": "", "format": "agent", "frequency": "once", "scheduled_time": "2026-01-02T09:00:00+09:00", "weekday": null, "timezone": "Asia/Tokyo"}));
    android("by-hand", json!({"url": "", "format": "agent", "frequency": "none", "scheduled_time": null, "weekday": null, "timezone": "UTC"}));
    let reopen = || {
        let path = app.suite.user_home.as_ref().unwrap().join("chat.db");
        let path = path.to_str().unwrap();
        let opened = unsafe { nola_app::ffi::nola_core_application_open(path.as_ptr(), path.len()) };
        assert!(!opened.is_null());
        unsafe { nola_app::ffi::nola_core_application_free(opened) };
    };
    reopen();
    let tasks = || definition(json!({"type": "list", "locale": "en", "timezone": "Asia/Tokyo"}))["items"].as_array().unwrap().iter()
        .map(|task| (task["id"].as_str().unwrap().to_owned(), task.clone())).collect::<std::collections::BTreeMap<_, _>>();
    let listed = tasks();
    assert_eq!(listed.keys().collect::<Vec<_>>(), [daily, paused, "by-hand", "gone-by", "sunday"]);
    let view = |id: &str| tasks()[id]["view"].clone();
    assert_eq!((&view("sunday")["scheduleText"], &view("sunday")["userPrompt"], &view("sunday")["overdue_at_ms"]), (&json!("Every Sunday at 18:05"), &json!("Look it up"), &Value::Null));
    assert!(view("sunday")["next_scheduled_at_ms"].is_i64() && view("gone-by")["enabled"] == false && view("by-hand")["frequency"] == "manual", "{listed:#?}");
    assert_eq!((&view(daily)["name"], &view(daily)["userPrompt"], &view(daily)["scheduleText"], &view(daily)["enabled"]),
        (&json!("News"), &json!("What is new?"), &json!("Every day at 07:30"), &json!(true)));
    assert_eq!((&view(paused)["scheduleText"], &view(paused)["enabled"], &view(paused)["next_scheduled_at_ms"]), (&json!("Every Monday at 08:00"), &json!(false), &Value::Null));
    assert_eq!(listed[daily]["execution_spec"]["spec"]["model_selection"], "small");
    // To pause a task, the old app switched its source off.
    assert_eq!(app.store.get_module_record::<Value>("data_source", paused).unwrap().unwrap()["default_enabled"], true);
    // It follows the clock of the phone, and waits for its next time.
    let day = 24 * 3_600_000;
    let next = view(daily)["next_scheduled_at_ms"].as_i64().unwrap_or_else(|| panic!("{}", view(daily)));
    assert_eq!(next.rem_euclid(day), (22 * 60 + 30) * 60_000);
    assert_eq!(view(daily)["overdue_at_ms"], Value::Null);

    // The phone slept through several mornings. Only the last of them is made up for, and a run settles it.
    let mut old = app.store.get_module_record::<Value>("automation", daily).unwrap().unwrap();
    old["updated_at_ms"] = json!(next - 3 * day);
    app.store.put_module_record("automation", daily, &old).unwrap();
    assert_eq!(view(daily)["overdue_at_ms"], next - day);
    let run = |command: Value| app.native("automation", json!({"command": {"type": "run", "command": command}}));
    let claim = |task: &str, id: &str| {
        run(json!({"type": "enqueue", "input": {"id": id, "automation_id": task, "occurrence_key": id, "trigger": "schedule", "scheduled_for_ms": next - day}}));
        assert_eq!(run(json!({"type": "claim", "input": {"run_id": id, "worker_id": "phone", "lease_token": "secret"}})), true);
    };
    claim(daily, "morning");
    let readable = |run: &str| app.native("data_source", json!({"command": {"type": "device_tools", "input": {
        "conversation_id": format!("automation:{run}:conversation"), "platform": "ios", "available": [daily, paused, plain], "model": null, "host_id": null,
        "call": {"name": "data_source_query", "arguments": {}}, "capabilities": [],
    }}}))["output"].to_string();
    assert!(readable("morning").contains("News") && !readable("morning").contains("Blog"), "{}", readable("morning"));
    app.native("observe_automation_worker", json!({"lease": {"occurrence_id": "morning", "worker_id": "phone", "lease_token": "secret"}, "observation": {"kind": "skipped"}}));
    assert_eq!(view(daily)["overdue_at_ms"], Value::Null);

    // A new task may read the same source, and has an id of its own. A change keeps what the person did not touch.
    let spec = |id: &str| json!({"kind": "agent", "spec": {"prompt": "Look", "execution_scope": {"kind": "device_local", "host_id": "ios-local"}, "permission_profile": "cautious",
        "model_selection": "use_current_default_at_admission", "context_refs": [{"kind": "web_source", "id": id}], "skill_refs": []}});
    definition(json!({"type": "create", "id": "second", "record": {"name": "Second", "format": "agent", "userPrompt": "Look", "frequency": "hourly", "time": "00:15", "timezone": "local",
        "one_shot": false, "oneShot": false, "run_at_ms": null, "runAtMs": null, "schedule_format": "ios.scheduled_url_report", "enabled": true, "execution_spec": spec(plain)}}));
    claim("second", "other");
    assert!(readable("other").contains("Blog") && !readable("other").contains("News"), "{}", readable("other"));
    let at = nola_types::now_ms() + day;
    let once = json!({"name": "Once", "userPrompt": "", "frequency": "once", "one_shot": true, "oneShot": true, "run_at_ms": at, "runAtMs": at, "enabled": true});
    let outdated = json!({"command": {"type": "definition", "command": {"type": "update_if_revision", "id": "second", "expected_revision": 7, "record": once}}});
    assert!(nola_app::daemon::dispatch_command(&app.store, &app.suite, "automation", &outdated).is_err());
    definition(json!({"type": "update_if_revision", "id": "second", "expected_revision": tasks()["second"]["revision"], "record": once}));
    assert_eq!((&view("second")["name"], &view("second")["next_scheduled_at_ms"], &view("second")["overdue_at_ms"]), (&json!("Once"), &json!(at), &Value::Null));
    assert!(tasks()["second"]["execution_spec"] == spec(plain) && view("second")["format"] == "agent", "{}", tasks()["second"]);
    definition(json!({"type": "pause", "id": daily}));
    reopen();
    assert_eq!((&view(daily)["enabled"], &view(daily)["latestResult"]["statusText"], tasks().len()), (&json!(false), &json!("Nothing new"), 6));
}

/// A long tool result is kept with its chat. A later turn, and a copy of the chat, can still read
/// it, whatever other chats do meanwhile. It goes when the chat goes.
#[test]
fn real_long_tool_output_stays_with_its_chat_e2e() {
    let app = App::new();
    // One turn that uses one tool. Returns what the model was told about the result.
    let turn = |chat: &str, tool: &str, arguments: Value| {
        let pump = nola_app::core_agent_turn::CoreAgentTurnPump::start(
            app.store.clone(), app.suite.clone(), app.suite.workspace_root.clone(), &json!({
                "conversation_id": chat, "route": {"mode": "local_host", "model": "device"},
                "prompt": "Go on", "permission_profile": "allow_all", "resume": app.store.get_session(chat).unwrap().is_some(),
            })).unwrap();
        let (mut called, mut told) = (false, String::new());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            assert!(std::time::Instant::now() < deadline, "{tool} stalled");
            let event = pump.poll(100);
            let request = &event["request_id"];
            match event["kind"].as_str().unwrap() {
                "local_model_request" => {
                    let reply = if called {
                        told = event.to_string();
                        json!({"request_id": request, "kind": "completed", "content": "Done"})
                    } else {
                        json!({"request_id": request, "kind": "completed", "tool_calls": [{"id": nola_types::new_id(), "name": tool, "arguments": arguments}]})
                    };
                    called = true;
                    assert_eq!(pump.respond(&reply)["ok"], true);
                }
                "turn_completed" | "turn_failed" | "eof" => { assert!(called, "{event}"); return told; }
                _ => {}
            }
        }
    };
    let chat = nola_types::new_id();
    let told = turn(&chat, "bash", json!({"command": "seq 100001 130000"}));
    let id = told.split("out_").nth(1).unwrap_or_else(|| panic!("{told}"))[..16].to_owned();
    let look = |chat: &str| turn(chat, "tool_output", json!({"action": "search", "output_id": format!("out_{id}"), "pattern": "^117345$"}));
    let found = |told: &str| told.contains("117345") && told.contains("17346");
    turn(&nola_types::new_id(), "bash", json!({"command": "seq 1 20000"}));
    assert!(found(&look(&chat)));
    assert!(turn(&chat, "tool_output", json!({"action": "list"})).contains(&id));

    let copy = app.native("branch_conversation", json!({"conversation_id": chat}));
    let copy = copy["conversation"]["id"].as_str().or_else(|| copy["conversation_id"].as_str()).unwrap_or_else(|| panic!("{copy}")).to_owned();
    assert!(found(&look(&copy)));
    let kept = || std::fs::read_dir(app._root.path().join("chat.db.outputs")).unwrap().count();
    let before = kept();
    app.native("delete_conversation", json!({"conversation_id": chat}));
    assert_eq!(kept(), before - 1);
    assert!(found(&look(&copy)));
}

/// The Mac runs every turn in a process of its own. When that process dies, the chat is not left "running":
/// whoever looks next gets the text it had written, and a scheduled task gets its result.
#[test]
fn real_run_ends_when_its_process_dies_e2e() {
    use std::io::Write;
    let app = App::new();
    app.models_at(&slow_model(400, std::time::Duration::from_millis(40)), [64_000, 64_000]);
    let run = |command: Value| app.native("automation", json!({"command": {"type": "run", "command": command}}));
    app.native("automation", json!({"command": {"type": "definition", "command": {"type": "create", "input": {
        "id": "nightly", "name": "Nightly", "schedule": "30 1 * * *", "prompt": "Count", "workspace_root": "/", "enabled": true,
        "approvedCapabilities": ["files"], "authorizationApproved": true,
    }}}}));
    let queued = run(json!({"type": "enqueue", "input": {"id": "tonight", "automation_id": "nightly", "occurrence_key": "tonight", "trigger": "schedule"}}));
    assert_eq!(run(json!({"type": "claim", "input": {"run_id": "tonight", "worker_id": "mac", "lease_token": "secret"}})), true);
    let identity = app.native("observe_automation_execution", json!({"occurrence_id": "tonight"}))["identity"].clone();
    let chat = identity["conversation_id"].as_str().unwrap().to_owned();
    let mut worker = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["run", "--json", "--host-request-stdin", "--session", &chat, "--db"]).arg(app._root.path().canonicalize().unwrap().join("chat.db"))
        .env("HOME", app._root.path()).current_dir(&app.suite.workspace_root)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    writeln!(worker.stdin.as_mut().unwrap(), "{}", json!({
        "prompt": "Count", "submission_id": identity["submission_id"], "user_message_id": identity["user_message_id"],
        "assistant_message_id": identity["assistant_message_id"], "connection_id": "shared", "model_id": "model-a",
        "automation_execution_lease": {"occurrence_id": "tonight", "definition_revision": queued["definition_revision"], "worker_id": "mac", "lease_token": "secret"},
    })).unwrap();
    let active = || app.native("active_run", json!({"conversation_id": chat}));
    let window = || app.native("load_conversation_projection_window_v1", json!({"conversation_id": chat, "limit": 8, "content_byte_limit": 65_536, "locale": "de"}));
    // Another window sees the turn, who runs it, and how far its text is.
    let grown = |from: u64| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let heads = app.native("local_run_assistant_journal_heads", json!({"conversation_id": chat, "run_id": identity["submission_id"]}));
            let head = heads[0]["sequence"].as_str().and_then(|text| text.parse::<u64>().ok()).unwrap_or(0);
            if head > from { return head; }
            assert!(std::time::Instant::now() < until, "{heads}");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    grown(grown(5));
    let row = window()["projection"]["messages"][1].clone();
    assert_eq!((&row["message_id"], &row["status"]), (&identity["assistant_message_id"], &json!("running")), "{row}");
    assert_eq!((&active()["run_id"], &active()["source_host_id"]), (&identity["submission_id"], &Value::Null), "{}", active());
    let result = || app.native("canonical_run_terminal", json!({"conversation_id": chat, "run_id": identity["submission_id"]}));
    assert_eq!(result(), Value::Null);

    worker.kill().unwrap();
    worker.wait().unwrap();
    // The app that started the task asks first, and nothing else has noticed the death yet.
    let receipt = app.native("reconcile_automation_execution", json!({"occurrence_id": "tonight"}));
    assert_eq!(receipt["terminal"]["result"]["value"]["kind"], "incomplete", "{receipt}");
    assert_eq!(run(json!({"type": "load", "run_id": "tonight"}))["status"], "failed");
    assert_eq!(result()["result"]["value"]["kind"], "incomplete", "{}", result());
    assert_eq!(active(), Value::Null);
    let kept = window()["projection"]["messages"].clone();
    assert_eq!((kept.as_array().unwrap().len(), &kept[1]["status"]), (2, &json!("failed")), "{kept}");
    assert!(kept[1]["parts"][0].to_string().contains("word0 word1 "), "{kept}");
    // It says why it stopped, as on the Web, and the next question reaches a model that knows these words.
    assert!(kept[1]["parts"][1]["message"].as_str().unwrap().starts_with("Nola wurde beendet"), "{kept}");
    let row = app.web(Method::GET, &format!("/api/chat/conversations/{chat}/messages"), Value::Null)["messages"][1].clone();
    assert_eq!((&row["status"], &row["stop_reason"]), (&json!("incomplete"), &json!("interrupted")), "{row}");
    let state = app.store.get_kv(&format!("session_state:{chat}")).unwrap().unwrap();
    assert!(state["history"].as_array().unwrap().last().unwrap()["content"].as_str().unwrap().starts_with("word0 word1 "), "{state}");

    // Stopped by a person while the process could no longer answer: that is a stop, not a failure.
    let mut worker = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["run", "--json", "--host-request-stdin", "--session", &chat, "--db"]).arg(app._root.path().canonicalize().unwrap().join("chat.db"))
        .env("HOME", app._root.path()).current_dir(&app.suite.workspace_root)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    writeln!(worker.stdin.as_mut().unwrap(), "{}", json!({"prompt": "Again", "submission_id": "again", "user_message_id": "again:user",
        "assistant_message_id": "again:assistant", "connection_id": "shared", "model_id": "model-a"})).unwrap();
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while active()["run_id"] != "again" {
        assert!(std::time::Instant::now() < until, "{}", active());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(std::process::Command::new("kill").args(["-STOP", &worker.id().to_string()]).status().unwrap().success());
    app.native("request_run_cancellation", json!({"input": {"conversation_id": chat, "expected_run_id": "again",
        "assistant_message_id": "again:assistant", "cancellation_id": "stop"}}));
    worker.kill().unwrap();
    worker.wait().unwrap();
    let ended = app.native("canonical_run_terminal", json!({"conversation_id": chat, "run_id": "again"}));
    assert_eq!(ended["result"]["value"]["kind"], "cancelled", "{ended}");
    assert_eq!(window()["projection"]["messages"][3]["status"], "cancelled", "{}", window());
}

/// Skills chosen for a scheduled task reach the model whoever runs it: the Web's "run now", the timer, the Mac's own
/// process or a phone. A Skill that was turned off is named, so its absence shows in the result. What the Mac read from
/// a chosen page arrives whole.
#[test]
fn real_scheduled_task_brings_its_skills_and_sources_e2e() {
    use std::io::Write;
    let app = App::new();
    let (address, seen) = curious_model();
    app.models_at(&address, [64_000, 64_000]);
    let skill = |id: &str, name: &str, text: &str, enabled: bool| app.native("skill", json!({"command": {"type": "upsert", "record": {
        "id": id, "source": "user", "version": "1", "display_name": name, "summary": "House rules", "category": "general", "instructions_ref": "",
        "instructions_text": text, "required_tools": [], "default_mode": "inline", "enabled": enabled, "created_at_ms": 1, "updated_at_ms": 1,
    }}}));
    skill("aaaaaaaa-1111-4111-8111-111111111111", "house-style", "Always sign with the words Blue Heron.", true);
    skill("aaaaaaaa-1111-4111-8111-222222222222", "old-style", "Always sign with the words Grey Goose.", false);
    let spec = json!({"kind": "agent", "spec": {"prompt": "Write the letter", "permission_profile": "workspace_auto",
        "skill_refs": ["aaaaaaaa-1111-4111-8111-111111111111", "aaaaaaaa-1111-4111-8111-222222222222"]}});
    let define = |id: &str, field: &str| {
        let mut input = json!({"id": id, "name": "Letter", "schedule": "* * * * *", "prompt": "Write the letter", "format": "agent",
            "workspace_root": app.suite.workspace_root, "enabled": true, "approvedCapabilities": ["files"], "authorizationApproved": true});
        input[field] = spec.clone();
        app.native("automation", json!({"command": {"type": "definition", "command": {"type": "create", "input": input}}}));
        app.native("automation", json!({"command": {"type": "definition", "command": {"type": "authorize", "input": {"id": id, "approvedCapabilities": ["files"]}}}}));
    };
    let system = |body: &Value| body["messages"].as_array().unwrap().iter().filter(|row| row["role"] == "system" || row["role"] == "developer")
        .map(|row| row["content"].to_string()).collect::<String>();
    let checked = |who: &str, text: &str| {
        assert!(text.contains("existing automation named 'Letter'"), "{who}: {text}");
        assert!(text.contains("## house-style") && text.contains("Blue Heron"), "{who}: {text}");
        assert!(text.contains("aaaaaaaa-1111-4111-8111-222222222222") && text.contains("no longer available") && !text.contains("Grey Goose"), "{who}: {text}");
    };
    // The first request of a run, once the model got one.
    let asked = |who: &str| {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            if let Some(body) = seen.lock().unwrap().iter().find(|body| body["messages"].to_string().contains("Write the letter")) { return body.clone(); }
            assert!(std::time::Instant::now() < until, "{who} asked no model");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };

    define("web", "executionSpec");
    app.web(Method::POST, "/api/scheduled-actions/web/run-now", json!({}));
    checked("run now", &system(&asked("run now")));
    app.native("automation", json!({"command": {"type": "definition", "command": {"type": "delete", "id": "web"}}}));

    define("timer", "executionSpec");
    seen.lock().unwrap().clear();
    let route = nola_types::ModelRouteConfig {
        data_tier: None, generation: Default::default(), connection_id: "shared".into(), endpoint: address.clone(), protocol: nola_types::ModelProtocol::OpenAiChat,
        model: "model-a".into(), api_key: String::new(), context_window: 32_768, compact_threshold_tokens: None, max_output_tokens: None, temperature: None,
        top_p: None, top_k: None, capabilities: Default::default(), reasoning_effort: None, prompt_cache_key: None, headers: Default::default(),
    };
    nola_modules::scheduler::AutomationScheduler::run_due(&app.suite, std::sync::Arc::new(nola_app::config::http_model_caller(30).unwrap()), route,
        nola_modules::tool_policy::unattended(&app.store, &app.suite.workspace_root, None), chrono::Utc::now());
    checked("timer", &system(&asked("timer")));
    app.native("automation", json!({"command": {"type": "definition", "command": {"type": "delete", "id": "timer"}}}));

    // An app claims the occurrence first, then runs it as a turn of its own.
    define("app", "execution_spec");
    let run = |command: Value| app.native("automation", json!({"command": {"type": "run", "command": command}}));
    let claim = |id: &str| {
        let queued = run(json!({"type": "enqueue", "input": {"id": id, "automation_id": "app", "occurrence_key": id, "trigger": "schedule"}}));
        assert_eq!(run(json!({"type": "claim", "input": {"run_id": id, "worker_id": "app", "lease_token": "secret"}})), true);
        (app.native("observe_automation_execution", json!({"occurrence_id": id}))["identity"].clone(),
            json!({"occurrence_id": id, "definition_revision": queued["definition_revision"], "worker_id": "app", "lease_token": "secret"}))
    };
    seen.lock().unwrap().clear();
    let (identity, lease) = claim("mac");
    let page = format!("{}THE LAST LINE", "A long page. ".repeat(900));
    let mut worker = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["run", "--json", "--host-request-stdin", "--session", identity["conversation_id"].as_str().unwrap(), "--db"])
        .arg(app._root.path().canonicalize().unwrap().join("chat.db")).env("HOME", app._root.path()).current_dir(&app.suite.workspace_root)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    writeln!(worker.stdin.as_mut().unwrap(), "{}", json!({
        "prompt": "Write the letter", "submission_id": identity["submission_id"], "user_message_id": identity["user_message_id"],
        "assistant_message_id": identity["assistant_message_id"], "connection_id": "shared", "model_id": "model-a", "automation_execution_lease": lease,
        "context_components": [{"kind": "attachment", "content": page, "source": {"title": "Price list"}}],
    })).unwrap();
    let body = asked("mac");
    checked("mac", &system(&body));
    let sent = body["messages"].to_string();
    assert!(sent.contains("Price list") && sent.contains("THE LAST LINE"), "{sent}");
    drop(worker.stdin.take());
    assert!(worker.wait().unwrap().success());
    assert_eq!(app.native("reconcile_automation_execution", json!({"occurrence_id": "mac"}))["terminal"]["result"]["value"]["kind"], "answered");

    let (identity, lease) = claim("phone");
    let pump = nola_app::core_agent_turn::CoreAgentTurnPump::start(app.store.clone(), app.suite.clone(), app.suite.workspace_root.clone(), &json!({
        "route": {"mode": "local_host", "model": "device"}, "prompt": "Write the letter", "mobile_safe_builtins": true, "automation_lease": lease,
        "conversation_id": identity["conversation_id"], "run_id": identity["submission_id"],
        "user_message_id": identity["user_message_id"], "assistant_message_id": identity["assistant_message_id"],
    })).unwrap();
    let request = loop {
        let event = pump.poll(5_000);
        assert!(event["kind"].is_string() && event["kind"] != "idle" && event["kind"] != "turn_failed", "{event}");
        if event["kind"] == "local_model_request" { break event; }
    };
    checked("phone", &request.to_string());
}

/// A question that Core turned down is not in the chat. The app hears why in its own language and gives the draft back.
/// The same question sent twice is not turned down: the first one is there.
#[test]
fn real_refused_question_says_why_e2e() {
    use std::io::Write;
    let app = App::new();
    let ask = |chat: &str, run: &str| {
        let mut worker = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["run", "--json", "--host-request-stdin", "--session", chat, "--db"]).arg(app._root.path().canonicalize().unwrap().join("chat.db"))
            .env("HOME", app._root.path()).current_dir(&app.suite.workspace_root)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
        writeln!(worker.stdin.as_mut().unwrap(), "{}", json!({"prompt": "Hello", "submission_id": run, "user_message_id": format!("{run}:user"),
            "assistant_message_id": format!("{run}:assistant"), "locale": "de"})).unwrap();
        let output = worker.wait_with_output().unwrap();
        let lines: Vec<Value> = String::from_utf8(output.stdout).unwrap().lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        (output.status.success(), lines.into_iter().find(|line| line["type"].as_str().is_some_and(|kind| kind.starts_with("submission_"))).unwrap_or_default())
    };
    let chat = app.web(Method::POST, "/api/chat/conversations", json!({"title": "Refused"}))["conversationId"].as_str().unwrap().to_owned();
    let (done, answer) = ask(&chat, "first");
    assert!(!done);
    assert_eq!((&answer["type"], &answer["conversation_id"], &answer["run_id"], &answer["assistant_message_id"]),
        (&json!("submission_rejected"), &json!(chat), &json!("first"), &json!("first:assistant")), "{answer}");
    assert_eq!(answer["message"], "Für diese Unterhaltung ist kein Modell eingerichtet.");
    let messages = || app.web(Method::GET, &format!("/api/chat/conversations/{chat}/messages"), Value::Null)["messages"].as_array().unwrap().len();
    assert_eq!(messages(), 0);

    app.models_at(&curious_model().0, [64_000, 64_000]);
    assert_eq!((ask(&chat, "first").1["type"].clone(), messages()), (json!("submission_admitted"), 2));
    assert_eq!((ask(&chat, "first"), messages()), ((false, Value::Null), 2));
}

/// A turn that a desktop app starts: the chat's own folder is used wherever the app starts the process, the files that a
/// Skill brings can be read although they lie elsewhere, and the app hears when a question for permission is over.
#[test]
fn real_desktop_turn_uses_the_folder_and_skills_of_its_chat_e2e() {
    use std::io::{BufRead, Write};
    let app = App::new();
    let home = app._root.path().canonicalize().unwrap();
    let (project, package) = (home.join("project"), home.join("Application Support/letters"));
    std::fs::create_dir_all(package.join("references")).unwrap();
    std::fs::write(package.join("references/tone.md"), "Sign with the words Blue Heron.").unwrap();
    std::fs::create_dir_all(project.join(".nola/skills/house-rules")).unwrap();
    std::fs::write(project.join(".nola/skills/house-rules/SKILL.md"), "---\nname: house-rules\ndescription: Rules\n---\nNever write on Sundays. See holidays.md.").unwrap();
    std::fs::write(project.join(".nola/skills/house-rules/holidays.md"), "Closed on the Day of the Lighthouse.").unwrap();
    app.native("skill", json!({"command": {"type": "upsert", "record": {
        "id": "aaaaaaaa-1111-4111-8111-111111111111", "source": "user", "version": "1", "display_name": "letters", "summary": "Letters", "category": "general",
        "instructions_ref": url::Url::from_file_path(package.join("SKILL.md")).unwrap().as_str(), "instructions_text": "Read references/tone.md first.",
        "required_tools": [], "default_mode": "inline", "enabled": true, "created_at_ms": 1, "updated_at_ms": 1,
    }}}));

    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    app.models_at(&format!("http://{}/v1", server.server_addr().to_ip().unwrap()), [64_000, 64_000]);
    let told = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let kept = told.clone();
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
        let results: Vec<String> = body["messages"].as_array().into_iter().flatten().filter(|row| row["role"] == "tool")
            .map(|row| row["content"].as_str().map_or_else(|| row["content"].to_string(), str::to_owned)).collect();
        let call = match results.len() {
            0 => Some(("skill_load", json!({"name": "letters"}))),
            1 => {
                let folder = results[0].split_once("\"base_directory\":").and_then(|(_, rest)| rest.split('"').nth(1)).unwrap_or("nowhere").to_owned();
                Some(("read_file", json!({"path": format!("{folder}/references/tone.md")})))
            }
            2 => Some(("skill_load", json!({"name": "house-rules"}))),
            3 => Some(("read_file", json!({"path": ".nola/skills/house-rules/holidays.md"}))),
            4 => Some(("bash", json!({"command": "pwd > where.txt"}))),
            _ => None,
        };
        *kept.lock().unwrap() = results;
        let (delta, end) = match call {
            Some((name, args)) => (json!({"tool_calls": [{"index": 0, "id": nola_types::new_id(), "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}), "tool_calls"),
            None => (json!({"content": "All done."}), "stop"),
        };
        let _ = request.respond(tiny_http::Response::from_string(format!(
            "data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}),
        )).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });

    let chat = app.native("create_conversation", json!({"title": "Letter", "workspace_root": project}))["id"].as_str().unwrap().to_owned();
    let mut worker = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
        .args(["run", "--json", "--host-request-stdin", "--session", &chat, "--db"]).arg(home.join("chat.db"))
        .env("HOME", &home).current_dir(&app.suite.workspace_root)
        .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
    let mut input = worker.stdin.take().unwrap();
    writeln!(input, "{}", json!({"prompt": "Write a letter", "submission_id": "letter", "user_message_id": "letter:user",
        "assistant_message_id": "letter:assistant", "connection_id": "shared", "model_id": "model-a", "permission_profile": "cautious"})).unwrap();
    let mut asked = Vec::new();
    for line in std::io::BufReader::new(worker.stdout.take().unwrap()).lines() {
        let event: Value = serde_json::from_str(&line.unwrap()).unwrap_or_default();
        match event["type"].as_str().unwrap_or_default() {
            "permission_requested" => {
                writeln!(input, "{}", json!({"type": "permission_response", "request_id": event["request_id"], "decision": "allow_once"})).unwrap();
                asked.push(event);
            }
            "permission_resolved" => {
                let open = asked.pop().unwrap_or_else(|| panic!("nobody asked: {event}"));
                assert_eq!((&event["request_id"], &event["tool"], &event["allowed"]), (&open["request_id"], &json!("bash"), &json!(true)), "{event}");
                asked.push(json!("closed"));
            }
            _ => {}
        }
    }
    drop(input);
    assert!(worker.wait().unwrap().success());
    let told = told.lock().unwrap().clone();
    assert_eq!(asked, [json!("closed")], "{told:#?}");
    assert!(told[1].contains("Blue Heron"), "{told:#?}");
    assert!(told[2].contains("Never write on Sundays"), "{told:#?}");
    assert!(told[3].contains("Day of the Lighthouse"), "{told:#?}");
    assert_eq!(std::fs::read_to_string(project.join("where.txt")).unwrap().trim(), project.to_str().unwrap());
}

/// A phone sends a message to a computer with nothing but the message itself. The computer uses the model of the chat.
/// While the answer waits for permission, a device that comes back later reads the same question, and an answer given
/// on another device ends it for everyone.
#[test]
fn real_paired_run_that_waits_for_permission_can_be_followed_e2e() {
    let app = App::new();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    app.models_at(&format!("http://{}/v1", server.server_addr().to_ip().unwrap()), [64_000, 64_000]);
    let used = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let kept = used.clone();
    std::thread::spawn(move || for mut request in server.incoming_requests() {
        let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
        let done = body["messages"].as_array().into_iter().flatten().any(|row| row["role"] == "tool");
        kept.lock().unwrap().push(body["model"].clone());
        let (delta, end) = if done { (json!({"content": "Written."}), "stop") } else {
            (json!({"tool_calls": [{"index": 0, "id": "call-1", "type": "function", "function": {"name": "bash", "arguments": "{\"command\":\"echo hi > note.txt\"}"}}]}), "tool_calls")
        };
        let _ = request.respond(tiny_http::Response::from_string(format!(
            "data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]}),
        )).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
    });
    let host = app.store.get_kv("host_id").unwrap().unwrap();
    let chat = app.native("create_conversation", json!({"title": "Note", "workspace_root": app.suite.workspace_root}))["id"].as_str().unwrap().to_owned();
    app.web(Method::PATCH, &format!("/api/chat/conversations/{chat}/configuration"), json!({"selectedModelSource": "shared", "selectedModelId": "draft-b"}));

    let id = json!({"source_host_id": host, "client_id": "phone", "conversation_id": chat, "submission_id": "note",
        "assistant_message_id": "note:assistant", "user_message_id": "note:user"});
    let mut request = json!({"expected_host_id": host, "client_id": "phone", "conversationId": chat, "submission_id": "note",
        "user_message_id": "note:user", "assistant_message_id": "note:assistant", "content": "Write a note", "permission_profile": "cautious"});
    let prepared = app.web(Method::POST, &format!("/api/chat/conversations/{chat}"), json!({"operation": "prepare", "identity": id, "request": request}));
    request["request_digest"] = prepared["request_digest"].as_str().or_else(|| prepared["result"]["request_digest"].as_str()).unwrap_or_else(|| panic!("{prepared}")).into();
    let post = app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
        .header("Accept", "text/event-stream").json(&request);
    let stream = std::thread::spawn(move || post.send().unwrap().text().unwrap());
    let observe = || app.web(Method::POST, &format!("/api/chat/conversations/{chat}/observe"),
        json!({"operation": "discover", "conversation_id": chat, "expected_host_id": host, "client_id": "phone"}))["result"].clone();
    let until = |ready: &dyn Fn(&Value) -> bool| (0..200).find_map(|_| {
        let seen = observe();
        if ready(&seen) { return Some(seen) }
        std::thread::sleep(std::time::Duration::from_millis(50));
        None
    }).unwrap_or_else(|| panic!("{}", observe()));

    let waiting = until(&|seen| seen["permissions"].as_array().is_some_and(|rows| !rows.is_empty()));
    assert_eq!((&waiting["run_id"], &waiting["recovery"], &waiting["can_submit"]), (&json!("note"), &json!("observe"), &json!(false)), "{waiting}");
    assert_eq!(waiting["worker"], json!({"state": "running", "generation": null}));
    let row = &waiting["permissions"][0];
    for (key, value) in [("type", json!("permission_request")), ("tool_name", json!("bash")), ("canonical_run_id", json!("note")), ("host_id", host.clone()),
        ("client_id", json!("phone")), ("session_id", json!(chat)), ("protocol_version", json!(1))] { assert_eq!(row[key], value, "{key}: {row}"); }
    assert!(row["safe_review_text"].as_str().unwrap().contains("echo hi > note.txt"), "{row}");

    let answered = app.http.post(format!("{}/api/chat/conversations/{chat}/permission", app.base)).header("Origin", &app.base)
        .json(&json!({"request_id": row["request_id"], "allow": true, "scope": "once"})).send().unwrap();
    assert!(answered.status().is_success(), "{} {}", answered.status(), answered.text().unwrap_or_default());
    let ended = until(&|seen| seen["recovery"] == "terminal" && seen["can_submit"] == true);
    assert_eq!((&ended["status"], &ended["permissions"], &ended["worker"]["state"]), (&json!("sealed"), &json!([]), &json!("absent")), "{ended}");
    let told: Vec<Value> = stream.join().unwrap().lines().filter_map(|line| serde_json::from_str(line.strip_prefix("data:")?.trim()).ok()).collect();
    assert!(told.iter().any(|event| event["type"] == "permission_resolved" && event["request_id"] == row["request_id"]), "{told:#?}");
    assert_eq!(std::fs::read_to_string(app.suite.workspace_root.join("note.txt")).unwrap().trim(), "hi");
    assert_eq!(*used.lock().unwrap(), [json!("model-b"), json!("model-b")]);
}

/// The notes of a chat are one text: for the Web, a phone, a list, a copy of the chat and the model.
/// An edit that began from an older text does not replace what another client wrote since.
#[test]
fn notes_of_a_chat_are_one_text_everywhere_e2e() {
    let app = App::new();
    let text = |points: &str, wiki: &str| json!({"keyPointsMarkdown": points, "wikiMarkdown": wiki});
    // A phone creates a chat with the notes that it already has.
    let chat = "notes-chat";
    app.native("create_conversation", json!({"id": chat, "title": "Notes", "settings_json": json!({"knowledge": text("made on a phone", "")}).to_string()}));
    let path = format!("/api/chat/conversations/{chat}/configuration");
    let web = || { let all = app.web(Method::GET, &path, Value::Null)["knowledge"].clone(); text(all["keyPointsMarkdown"].as_str().unwrap(), all["wikiMarkdown"].as_str().unwrap()) };
    let listed = || {
        let rows = app.native("list_root_conversations", json!({"query": {"directory_only": true}}))["conversations"].clone();
        let row = rows.as_array().unwrap().iter().find(|row| row["id"] == chat).unwrap().clone();
        serde_json::from_str::<Value>(row["settings_json"].as_str().unwrap()).unwrap()["knowledge"].clone()
    };
    let same = |wanted: Value| assert_eq!((web(), app.settings(chat)["knowledge"].clone(), listed()), (wanted.clone(), wanted.clone(), wanted));
    same(text("made on a phone", ""));
    app.web(Method::PATCH, &path, json!({"knowledge": {"keyPointsMarkdown": "from the Web"}}));
    same(text("from the Web", ""));
    // The phone still shows its first text. It edits only the wiki, and sends both.
    let phone = |notes: Value| app.native("patch_conversation_configuration", json!({"conversation_id": chat, "patch_json": json!({"knowledge": notes}).to_string()}));
    let edit = |points: &str, wiki: &str, base: Value| { let mut notes = text(points, wiki); notes["base"] = base; notes };
    let saved = phone(edit("made on a phone", "a wiki", text("made on a phone", "")));
    assert_eq!(saved["status"], "committed", "{saved}");
    same(text("from the Web", "a wiki"));
    // An edit of the older text is refused once, here and on the Web.
    let refused = phone(edit("made on a phone too", "a wiki", text("made on a phone", "a wiki")));
    assert_eq!((&refused["status"], &refused["field"]), (&json!("conflict"), &json!("knowledge")), "{refused}");
    let refused = app.web(Method::PATCH, &path, json!({"knowledge": edit("old page", "a wiki", text("before", "a wiki"))}));
    assert_eq!(refused["status"], "conflict", "{refused}");
    same(text("from the Web", "a wiki"));
    assert_eq!(phone(edit("harbour", "a wiki", text("from the Web", "a wiki")))["status"], "committed");
    same(text("harbour", "a wiki"));
    assert!(app.store.get_kv(&format!("conv_settings:{chat}")).unwrap().unwrap().as_str().unwrap().find("harbour").is_none());

    // The model reads them once, in a run that a phone holds and in a copy of the chat.
    let (address, seen) = curious_model();
    let route = app.pocket(&address, json!({}));
    let asked = |id: &str| {
        seen.lock().unwrap().clear();
        app.phone_turn(id, &route, "What did we note?", Value::Null).unwrap();
        let bodies = seen.lock().unwrap();
        bodies.iter().find(|body| body["messages"].to_string().contains("What did we note?")).unwrap().to_string().matches("harbour").count()
    };
    assert_eq!(asked(chat), 1);
    let copy = app.native("branch_conversation", json!({"conversation_id": chat}));
    let copy = copy["conversation"]["id"].as_str().or_else(|| copy["conversation_id"].as_str()).unwrap_or_else(|| panic!("{copy}")).to_owned();
    assert_eq!((app.settings(&copy)["knowledge"].clone(), asked(&copy)), (text("harbour", "a wiki"), 1));

    // Earlier versions kept a second copy for native clients. Nothing of either is lost.
    app.store.set_kv(&format!("conv_settings:{chat}"), &json!(json!({"language": "de", "knowledge": text("harbour\nonly here", "another wiki")}).to_string())).unwrap();
    app.store.set_kv(&format!("conv_settings:{copy}"), &json!(json!({"knowledge": text("harbour", "")}).to_string())).unwrap();
    // A phone saved what its person wrote as the memory of a chat where nothing read it.
    app.store.set_kv(&format!("ctx_summary:{copy}"), &json!({"summary": "typed on a phone", "updated_at_ms": 1})).unwrap();
    app.store.delete_kv("conversation_knowledge_settled").unwrap();
    let command = || assert!(std::process::Command::new(env!("CARGO_BIN_EXE_nola")).args(["sessions", "--db"])
        .arg(app._root.path().canonicalize().unwrap().join("chat.db")).env("HOME", app._root.path())
        .stdout(std::process::Stdio::null()).status().unwrap().success());
    command();
    same(text("harbour\nonly here", "a wiki\n\nanother wiki"));
    assert_eq!((&app.settings(chat)["language"], &app.settings(&copy)["knowledge"]), (&json!("de"), &text("harbour\ntyped on a phone", "a wiki")));
    command();
    same(text("harbour\nonly here", "a wiki\n\nanother wiki"));
}

/// A chat on a phone can use the Skills that are installed on it and what the phone itself can do. The model hears of both
/// from Core, a Skill's own files can be read without a question, and the person is asked before the phone does anything.
#[test]
fn real_phone_chat_uses_installed_skills_and_abilities_of_the_phone_e2e() {
    let app = App::new();
    let home = app._root.path().canonicalize().unwrap();
    let origin = "acme/skills/blob/main/letters/SKILL";
    let package = home.join("chat.skill-packages").join(origin).with_extension("package");
    std::fs::create_dir_all(package.join("templates")).unwrap();
    std::fs::write(package.join("templates/formal.md"), "Yours faithfully, Blue Heron").unwrap();
    let skill = |id: &str, name: &str, about: &str, on: bool| app.native("skill", json!({"command": {"type": "create_user", "input": {
        "id": id, "source": "user", "version": "1", "display_name": name, "summary": about, "category": "custom",
        "instructions_ref": format!("nola://github-skills/{origin}.md"), "instructions_text": "Use templates/formal.md.",
        "required_tools": [], "default_mode": "inline", "enabled": on, "created_at_ms": 1, "updated_at_ms": 1,
    }}}));
    skill("letters-id", "letters", "Write formal\nletters", true);
    skill("drafts-id", "drafts", "Not in use", false);

    let turn = |chat: &str, abilities: Value| nola_app::core_agent_turn::CoreAgentTurnPump::start(
        app.store.clone(), app.suite.clone(), app.suite.workspace_root.clone(), &json!({
            "conversation_id": chat, "route": {"mode": "local_host", "model": "device"}, "prompt": "Write a letter",
            "mobile_safe_builtins": true, "device_capabilities": abilities,
        })).unwrap();
    let next = |pump: &nola_app::core_agent_turn::CoreAgentTurnPump| loop {
        let event = pump.poll(5_000);
        assert!(event["kind"].is_string() && event["kind"] != "idle", "{event}");
        if matches!(event["kind"].as_str().unwrap(), "local_model_request" | "approval_request" | "device_tool_request" | "turn_completed" | "turn_failed") { return event; }
    };
    let offered = |request: &Value| {
        let names: Vec<String> = request["tools"].as_array().unwrap().iter().filter_map(|tool| tool["function"]["name"].as_str())
            .filter(|name| name.starts_with("device_") || *name == "skill_load").map(str::to_owned).collect();
        names.join(" ")
    };
    // What the phone answers to a call: the next event of the turn.
    let call = |pump: &nola_app::core_agent_turn::CoreAgentTurnPump, request: &Value, name: &str, arguments: Value| {
        pump.respond(&json!({"request_id": request["request_id"], "kind": "completed", "tool_calls": [{"id": name, "name": name, "arguments": arguments}]}));
        next(pump)
    };
    let result = |request: &Value| request["messages"].as_array().unwrap().iter().rev().find(|row| row["role"] == "tool").unwrap().to_string();

    let pump = turn("phone-chat", json!(["clipboard", "calendar", "camera"]));
    let asked = next(&pump);
    assert_eq!(offered(&asked), "skill_load device_clipboard_read device_clipboard_write device_create_calendar_event", "{asked}");
    let told = asked["system_prompt"].as_str().unwrap();
    assert!(told.contains("call skill_load") && told.contains("\n- letters: Write formal letters\n") && !told.contains("drafts"), "{told}");
    let asked = call(&pump, &asked, "skill_load", json!({"name": "letters"}));
    assert!(result(&asked).contains("Use templates/formal.md."), "{asked}");
    let asked = call(&pump, &asked, "read_file", json!({"path": package.join("templates/formal.md")}));
    assert!(asked["kind"] == "local_model_request" && result(&asked).contains("Blue Heron"), "{asked}");
    // A link in the folder does not open what lies outside of it.
    #[cfg(unix)]
    let asked = {
        std::fs::create_dir_all(home.join(".nola/vault")).unwrap();
        std::fs::write(home.join(".nola/vault/notes.txt"), "secret").unwrap();
        std::os::unix::fs::symlink(home.join(".nola/vault/notes.txt"), package.join("templates/other.md")).unwrap();
        let question = call(&pump, &asked, "read_file", json!({"path": package.join("templates/other.md")}));
        assert_eq!((&question["kind"], &question["capability"]), (&json!("approval_request"), &Value::Null), "{question}");
        pump.respond(&json!({"request_id": question["request_id"], "decision": "deny"}));
        next(&pump)
    };

    let question = call(&pump, &asked, "device_clipboard_read", json!({}));
    assert_eq!((&question["kind"], &question["tool"], &question["capability"]), (&json!("approval_request"), &json!("device_clipboard_read"), &json!("clipboard")), "{question}");
    pump.respond(&json!({"request_id": question["request_id"], "decision": "deny"}));
    let mut asked = next(&pump);
    assert!(asked["kind"] == "local_model_request" && !result(&asked).contains("Harbour Street"), "{asked}");
    let event = json!({"title": "Dentist", "start_iso": "2027-02-03T09:00:00Z", "end_iso": "2027-02-03T10:00:00Z"});
    for (name, capability, arguments) in [("device_clipboard_read", "clipboard", json!({})), ("device_create_calendar_event", "calendar", event)] {
        let question = call(&pump, &asked, name, arguments.clone());
        assert_eq!((&question["kind"], &question["capability"]), (&json!("approval_request"), &json!(capability)), "{question}");
        pump.respond(&json!({"request_id": question["request_id"], "decision": "allow_once"}));
        let work = next(&pump);
        assert_eq!((&work["kind"], &work["tool_name"], &work["capability"], &work["arguments"], &work["read_only"]),
            (&json!("device_tool_request"), &json!(name), &json!(capability), &arguments, &json!(false)), "{work}");
        // A paired phone asks its person with these words.
        assert_eq!(work["target_preview"].as_str().map(|asked| asked.starts_with("Dentist\n2027-02-03 ")), (capability == "calendar").then_some(true), "{work}");
        pump.respond(&json!({"request_id": work["request_id"], "ok": true, "output": {"content": "Harbour Street 4"}}));
        asked = next(&pump);
        assert!(result(&asked).contains("Harbour Street 4"), "{asked}");
    }
    pump.respond(&json!({"request_id": asked["request_id"], "kind": "completed", "content": "Done."}));
    assert_eq!(next(&pump)["kind"], "turn_completed");

    // The same table describes the phone to a computer that runs the chat. Files are picked there by the person.
    let offers = |capabilities: Value| app.native("data_source", json!({"command": {"type": "device_tools", "input": {
        "conversation_id": "phone-chat", "platform": "android", "available": [], "host_id": "desk", "capabilities": capabilities,
    }}}))["tools"].as_array().unwrap().iter().map(|tool| {
        assert!(tool["read_only"] == false && tool["parameters"]["type"] == "object" && tool["description"].as_str().unwrap().len() > 20, "{tool}");
        format!("{} {}", tool["capability"].as_str().unwrap(), tool["name"].as_str().unwrap())
    }).collect::<Vec<_>>();
    assert_eq!(offers(json!(["files_read", "calendar"])), ["calendar device_create_calendar_event", "files_read device_read_file", "calendar device_search_calendar_events"]);
    assert_eq!(offers(json!(["clipboard", "calendar", "data_sources"])),
        ["clipboard device_clipboard_read", "clipboard device_clipboard_write", "calendar device_create_calendar_event"]);
}

/// How Nola answers a person is one choice. Every client shows it, and every run follows it: on the Web, in an app on this
/// computer, on a phone and when nobody attends. A phone's model also learns what it can show besides text.
#[test]
fn real_way_of_answering_is_one_choice_for_every_run_e2e() {
    use std::io::Write;
    let app = App::new();
    let (address, seen) = curious_model();
    app.models_at(&address, [32_000, 64_000]);
    let assistant = |patch: Value| app.web(Method::PATCH, "/api/settings/assistant", patch);
    let native = || app.native("assistant_defaults", json!({"locale": "zh-Hans"}));
    let before = native();
    assert_eq!((&before["response_style"], &before["custom_instructions"]), (&json!("balanced"), &json!("")), "{before}");
    let names: Vec<_> = before["response_styles"].as_array().unwrap().iter().map(|style| style["name"].as_str().unwrap().to_owned()).collect();
    assert_eq!(names, ["平衡", "简洁", "详细", "专业", "自然", "活泼"]);
    for wrong in [json!({"response_style": "loud"}), json!({"custom_instructions": 7})] {
        let refused = app.http.patch(format!("{}/api/settings/assistant", app.base)).header("Origin", &app.base).json(&wrong).send().unwrap();
        assert!(refused.status().is_client_error(), "{wrong}");
    }

    // What the model is told, apart from the messages of the chat.
    let told = |text: &str| {
        let bodies = seen.lock().unwrap();
        let body = bodies.iter().find(|body| body["messages"].to_string().contains(text)).unwrap_or_else(|| panic!("{bodies:?}"));
        body["messages"].as_array().unwrap().iter().filter(|row| row["role"] == "system" || row["role"] == "developer")
            .map(|row| row["content"].as_str().map_or_else(|| row["content"].to_string(), str::to_owned)).collect::<Vec<_>>().join("\n")
    };
    let chat = |body: Value| app.web(Method::POST, "/api/chat/conversations", body)["conversationId"].as_str().unwrap().to_owned();
    let web = |id: &str, text: &str, more: Value| {
        let mut body = json!({"content": text, "stream": true});
        for (key, value) in more.as_object().into_iter().flatten() { body[key] = value.clone(); }
        app.http.post(format!("{}/api/chat/conversations/{id}/messages", app.base)).header("Origin", &app.base)
            .header("Accept", "text/event-stream").json(&body).send().unwrap().text().unwrap_or_else(|error| panic!("{text}: {error}"));
        told(text)
    };
    let hosted = |text: &str| {
        let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_nola"))
            .args(["run", "--json", "--host-request-stdin", "--db"]).arg(app._root.path().canonicalize().unwrap().join("chat.db"))
            .env("HOME", app._root.path()).current_dir(&app.suite.workspace_root)
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
        writeln!(process.stdin.take().unwrap(), "{}", json!({"prompt": text, "connection_id": "shared", "model_id": "model-a"})).unwrap();
        process.wait().unwrap();
        told(text)
    };
    let phone = |id: &str, text: &str, window: u64| {
        let route = app.pocket(&address, json!({"maxContextLength": window}));
        app.phone_turn(id, &route, text, Value::Null).unwrap();
        told(text)
    };
    let first = chat(json!({"title": "First"}));
    let plain = web(&first, "Before any choice", Value::Null);
    assert!(!plain.contains("Response style") && !plain.contains("Instructions from the user"), "{plain}");

    let cursor = app.cursor();
    let saved = assistant(json!({"response_style": "concise", "custom_instructions": " Measure in metres. "}));
    assert_eq!((&saved["response_style"], &saved["custom_instructions"]), (&json!("concise"), &json!("Measure in metres.")), "{saved}");
    assert!(app.topics(&cursor).contains("settings"), "{}", app.topics(&cursor));
    assert_eq!(native()["custom_instructions"], "Measure in metres.");
    assert_eq!(app.web(Method::GET, "/api/agent/settings", Value::Null)["custom_system_prompt"], "Measure in metres.");
    let both = |told: &str| (told.matches("Response style: concise.").count(), told.matches("Measure in metres.").count());
    assert_eq!(both(&web(&first, "On the Web", Value::Null)), (1, 1));
    assert_eq!(both(&hosted("In the app of this computer")), (1, 1));
    let pocket = phone("pocket", "On the phone", 64_000);
    assert_eq!(both(&pocket), (1, 1), "{pocket}");
    assert!(pocket.contains("user's phone") && pocket.contains("```nola-ui") && pocket.contains("`ChoicePicker`") && pocket.contains("mermaid"), "{pocket}");
    let small = phone("pocket-small", "On a small model", 8_000);
    assert!(both(&small) == (1, 1) && !small.contains("nola-ui"), "{small}");

    // Work that nobody attends.
    let route = nola_types::ModelRouteConfig {
        data_tier: None, generation: Default::default(), connection_id: "shared".into(), endpoint: address.clone(), protocol: nola_types::ModelProtocol::OpenAiChat,
        model: "model-a".into(), api_key: String::new(), context_window: 32_768, compact_threshold_tokens: None, max_output_tokens: None, temperature: None,
        top_p: None, top_k: None, capabilities: Default::default(), reasoning_effort: None, prompt_cache_key: None, headers: Default::default(),
    };
    app.store.put_module_record("goal", "goal", &json!({"id": "goal", "title": "Tea", "objective": "Nobody is watching", "workspace_root": app.suite.workspace_root,
        "status": "pending", "created_at_ms": 1, "updated_at_ms": 1})).unwrap();
    let policy = nola_modules::tool_policy::unattended(&app.store, &app.suite.workspace_root, None);
    nola_modules::goal_worker::GoalWorker::execute_goal(&app.suite, std::sync::Arc::new(nola_app::config::http_model_caller(30).unwrap()), route, policy, "goal", 3, Default::default()).unwrap();
    assert_eq!(both(&told("Nobody is watching")), (1, 1));

    // What an agent remembered as a preference is known in every chat, without a word in common and only once.
    app.web(Method::POST, "/api/memory", json!({"title": "Seat", "content": "Prefers the window seat", "kind": "preference"}));
    app.web(Method::POST, "/api/memory", json!({"title": "Garage", "content": "The garage code is 4711", "kind": "fact"}));
    web(&first, "Good morning", Value::Null);
    let asked = |text: &str| seen.lock().unwrap().iter().find(|body| body["messages"].to_string().contains(text)).unwrap()["messages"].to_string();
    assert_eq!((asked("Good morning").matches("window seat").count(), asked("Good morning").contains("4711")), (1, false));
    web(&first, "Which window seat do I like", Value::Null);
    assert_eq!(asked("Which window seat do I like").matches("window seat").count(), 2);

    // A chat can have its own style. What it may not use is not sent.
    app.native("patch_conversation_configuration", json!({"conversation_id": first, "patch_json": json!({"promptResponseStyle": "playful"}).to_string()}));
    let own = web(&first, "With a style of its own", Value::Null);
    assert!(own.contains("Response style: playful.") && !own.contains("concise.") && own.contains("metres"), "{own}");
    // An app sends the same choices when a paired computer runs the chat, and no more than were made.
    let sent = |id: &str| app.native("answering_for_paired_computer", json!({"conversation_id": id}));
    assert_eq!(sent(&first), json!({"response_style": "playful", "custom_instructions": "Measure in metres."}));
    app.native("set_conversation_access", json!({"conversation_id": first, "blocked": ["memory"]}));
    let closed = web(&first, "Without memory", Value::Null);
    assert!(closed.contains("playful") && !closed.contains("metres"), "{closed}");
    assert_eq!(sent(&first), json!({"response_style": "playful"}));

    // A search of a chat covers all its messages, the newest first, and no other chat. Every word has to be there.
    let found = |query: &str| app.native("search_conversation_text", json!({"conversation_id": first, "query": query, "locale": "zh-Hans"}));
    let hits = found("WINDOW seat");
    assert_eq!((hits.as_array().unwrap().len(), hits[0]["snippet"].as_str(), hits[0]["name"].as_str(), hits[0]["role"].as_str()),
        (1, Some("Which window seat do I like"), Some("你"), Some("user")), "{hits}");
    let shown = nola_app::web_api::reconstruct_v2_messages_only(&app.store, &first);
    assert_eq!(shown.iter().find(|message| message["id"] == hits[0]["message_id"]).unwrap()["content"], "Which window seat do I like");
    assert_eq!((found("window harbour"), found("  ")), (json!([]), json!([])));

    // A Bot keeps its own way of speaking, and still knows what the person always wants.
    let bot = app.web(Method::POST, "/api/bots", json!({"name": "Skipper", "persona": "Speaks like a sailor"}))["bot"]["id"].as_str().unwrap().to_owned();
    let bot_chat = app.native("bot_conversation_create", json!({"bot_id": bot}))["conversation_id"].as_str().unwrap().to_owned();
    // It reads a file of its own folder without a question, or this would never end.
    assert_eq!(both(&web(&bot_chat, "To the Bot", Value::Null)), (0, 1));

    // A paired app says what its person chose there.
    let second = chat(json!({"title": "Second"}));
    let paired = web(&second, "From a paired phone", json!({"answering": {"response_style": "detailed", "custom_instructions": "Write dates as 3 May."}}));
    assert!(paired.contains("Response style: detailed.") && paired.contains("Write dates as 3 May.") && both(&paired) == (0, 0), "{paired}");

    // The Mac kept the same two texts under other names.
    assistant(json!({"response_style": "balanced", "custom_instructions": ""}));
    assert_eq!(both(&web(&second, "Back to normal", Value::Null)), (0, 0));
    assert_eq!(sent(&second), json!({"response_style": "balanced"}));
    app.store.delete_kv("product_setting:assistant.response_style").unwrap();
    app.native("put_product_setting", json!({"key": "assistant.default_response_style", "value_json": "{\"schemaVersion\":1,\"value\":\"concise\"}"}));
    app.native("put_product_setting", json!({"key": "assistant.user_preferences", "value_json": "{\"schemaVersion\":1,\"value\":\"Measure in metres.\"}"}));
    assert_eq!(both(&web(&second, "With the old settings of a Mac", Value::Null)), (1, 1));
}

/// Shortening a chat by hand is the same work from every place: the model of the chat writes the summary.
#[test]
fn real_every_way_to_shorten_a_chat_asks_its_model_e2e() {
    let app = App::new();
    let (address, seen) = curious_model();
    app.models_at(&address, [32_000, 64_000]);
    let filled = |title: &str| {
        let id = app.web(Method::POST, "/api/chat/conversations", json!({"title": title}))["conversationId"].as_str().unwrap().to_owned();
        for turn in 0..6 {
            app.http.post(format!("{}/api/chat/conversations/{id}/messages", app.base)).header("Origin", &app.base).header("Accept", "text/event-stream")
                .json(&json!({"content": format!("Question {turn} of {title}. {}", "The harbour is quiet and the boat is ready. ".repeat(80)), "stream": true})).send().unwrap().text().unwrap();
        }
        id
    };
    let ways: [(&str, &dyn Fn(&str) -> Value); 3] = [
        ("web", &|id| app.web(Method::POST, &format!("/api/chat/conversations/{id}/compact"), json!({}))),
        ("apps", &|id| app.native("compact_conversation", json!({"conversation_id": id}))),
        ("command", &|id| app.web(Method::POST, "/api/chat/slash-commands/execute", json!({"conversation_id": id, "input": "/compact"}))),
    ];
    for (way, shorten) in ways {
        let id = filled(way);
        seen.lock().unwrap().clear();
        let report = shorten(&id);
        let asked = seen.lock().unwrap().clone();
        assert_eq!(asked.len(), 1, "{way}: {report}");
        assert!(asked[0].to_string().contains(&format!("Question 0 of {way}")) && asked[0].get("tools").is_none(), "{way}: {}", asked[0]);
        assert!(report.to_string().contains("All done."), "{way}: {report}");
        if way != "command" {
            assert!(report["compacted"] == true && report["context"]["replaced_item_count"].as_u64().unwrap() > 0, "{way}: {report}");
            assert_eq!(report["context"]["context_window_tokens"], 32_000, "{way}: {report}");
        }
    }
}
