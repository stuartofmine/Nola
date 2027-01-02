// SPDX-License-Identifier: AGPL-3.0-only
//! Turning models on and off, and choosing a Bot beside the message field: one real Web Host and
//! the native command surface, on the same store at the same time.
use super::shared_state::App;
use reqwest::Method;
use serde_json::{json, Value};

fn web_model(app: &App, connection: &str, name: &str) -> Value {
    app.web(Method::GET, "/api/model-profiles", Value::Null)["profiles"].as_array().unwrap().iter()
        .find(|p| p["endpoint"]["id"] == connection && p["modelName"] == name).unwrap_or_else(|| panic!("{connection}/{name}")).clone()
}

fn native_models(app: &App) -> Vec<String> {
    let listed = app.native("model", json!({"command": {"type": "list_profiles"}}));
    let mut names: Vec<_> = listed["items"].as_array().unwrap().iter().filter(|p| p["enabled"] == true).map(|p| p["model_name"].as_str().unwrap().to_owned()).collect();
    names.sort();
    names
}

fn switch(app: &App, body: Value) -> Value { app.web(Method::POST, "/api/model-profiles/availability", body)["change"].clone() }

#[test]
fn real_model_switch_works_at_once_in_every_client_e2e() {
    let app = App::new();
    app.models_at("http://127.0.0.1:9/v1", [32_000, 64_000]);
    app.native("put_product_setting", json!({"key": "chat.default_model", "value_json": json!({"version": 1, "selection":
        {"kind": "profile", "profile_id": "conn:shared:chat_completions:model-a"}}).to_string()}));
    app.web(Method::POST, "/api/model-profiles", json!({"connection_id": "shared", "model": "model-a"}));
    assert_eq!(native_models(&app), ["model-a", "model-b"]);
    let chat = app.web(Method::POST, "/api/chat/conversations", json!({"selectedModelSource": "shared", "selectedModelId": "draft-a"}))["id"].as_str().unwrap().to_owned();

    // The default goes off: both pickers lose it at once, and new chats have another one.
    let cursor = app.cursor();
    let change = switch(&app, json!({"connection_id": "shared", "model_ids": ["model-a"], "enabled": false}));
    assert_eq!((&change["previous_default_model"]["model_id"], &change["default_model"]["model_id"]), (&json!("model-a"), &json!("model-b")), "{change}");
    assert_eq!((web_model(&app, "shared", "model-a")["enabled"].clone(), native_models(&app)), (json!(false), vec!["model-b".to_owned()]));
    assert!(app.topics(&cursor).contains("models"), "{}", app.topics(&cursor));
    let settings = app.web(Method::GET, "/api/agent/settings", Value::Null);
    assert_eq!(settings["default_chat_model_resolution"]["model_id"], "model-b", "{}", settings["default_chat_model_resolution"]);
    // A chat that named the model says so; it never moves to another account by itself.
    let reply = app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
        .json(&json!({"content": "hello", "stream": false})).send().unwrap();
    assert_eq!(reply.status(), 400);
    assert_eq!(reply.json::<Value>().unwrap()["code"], "model_not_configured");

    // Undo gives back the default and every value of the model. Core names the words and the command for it.
    assert_eq!(change["notice"], json!({"text": "defaultMoved", "name": "model-b"}), "{change}");
    assert_eq!(change["undo"], json!({"type": "set_availability", "connection_id": "shared", "model_ids": ["model-a"], "enabled": true, "default_model_id": "model-a", "default_pinned": true}));
    let change = switch(&app, change["undo"].clone());
    assert_eq!(change["default_model"]["model_id"], "model-a", "{change}");
    assert_eq!((web_model(&app, "shared", "model-a")["parameters"]["maxContextLength"].clone(), native_models(&app).len()), (json!(32_000), 2));

    // A phone switches by profile. Its page also lists what is off; its picker does not.
    let all = || { let listed = app.native("model", json!({"command": {"type": "list_profiles", "include_off": true}}));
        listed["items"].as_array().unwrap().iter().map(|p| format!("{}:{}", p["model_name"].as_str().unwrap(), p["enabled"])).collect::<std::collections::BTreeSet<_>>() };
    let id = "conn:shared:chat_completions:model-b";
    app.native("model", json!({"command": {"type": "set_availability", "profile_id": id, "enabled": false}}));
    assert_eq!((native_models(&app), all()), (vec!["model-a".to_owned()], ["model-a:true".to_owned(), "model-b:false".to_owned()].into()));
    app.native("model", json!({"command": {"type": "set_availability", "profile_id": id, "enabled": true}}));
    assert_eq!((native_models(&app).len(), all().len()), (2, 2));

    // The same from a native client, and the whole connection.
    let native = |body: Value| app.native("model", json!({"command": body}));
    native(json!({"type": "set_availability", "connection_id": "shared", "enabled": false}));
    assert_eq!((web_model(&app, "shared", "model-b")["endpoint"]["enabled"].clone(), native_models(&app).len()), (json!(false), 0));
    native(json!({"type": "set_availability", "connection_id": "shared", "enabled": true}));
    assert_eq!(native_models(&app), ["model-a", "model-b"]);

    // A phone has its default only under its own name. It gets another one, and undo gives back the first.
    let pinned = || app.native("get_product_setting", json!({"key": "chat.default_model"})).to_string();
    app.native("put_product_setting", json!({"key": "chat.default_model", "value_json": json!({"version": 1, "selection": {"kind": "profile", "profile_id": id}}).to_string()}));
    let change = native(json!({"type": "set_availability", "profile_id": id, "enabled": false}));
    assert_eq!(change["notice"], json!({"text": "defaultMoved", "name": "model-a"}), "{change}");
    assert!(pinned().contains("conn:shared:chat_completions:model-a"), "{}", pinned());
    native(change["undo"].clone());
    assert!(pinned().contains(id), "{}", pinned());

    // A connection with its own record, as the Mac and the command line save it.
    native(json!({"type": "import_connection", "enable_models": true, "connection": {"id": "managed", "display_name": "Managed", "base_url": "http://127.0.0.1:9/v1",
        "protocols": ["chat_completions"], "provider": "deepseek"}, "models": [{"model_id": "m-1"}, {"model_id": "m-2"}, {"model_id": "m-3", "context_window": 9000}]}));
    switch(&app, json!({"connection_id": "managed", "model_ids": ["m-3"], "enabled": false}));
    assert_eq!((web_model(&app, "managed", "m-3")["enabled"].clone(), native_models(&app)), (json!(false), ["m-1", "m-2", "model-a", "model-b"].map(str::to_owned).to_vec()));
    // All off, then back: the one that was off before stays off.
    let change = switch(&app, json!({"connection_id": "managed", "model_ids": ["m-1", "m-2", "m-3"], "enabled": false}));
    assert_eq!((&change["notice"], &change["undo"]["model_ids"]), (&json!({"text": "turnedOff", "count": 2}), &json!(["m-1", "m-2"])), "{change}");
    let change = native(change["undo"].clone());
    assert_eq!((web_model(&app, "managed", "m-3")["enabled"].clone(), &change["notice"], &change["undo"]), (json!(false), &Value::Null, &Value::Null), "{change}");
    native(json!({"type": "set_availability", "connection_id": "managed", "model_ids": ["m-3"], "enabled": true}));
    assert_eq!(web_model(&app, "managed", "m-3")["enabled"], true);

    // The whole connection at once: its models go off in every client and come back as they were.
    native(json!({"type": "set_availability", "connection_id": "managed", "model_ids": ["m-2"], "enabled": false}));
    let shown = || { let row = web_model(&app, "managed", "m-1"); (row["endpoint"]["enabled"].clone(), native_models(&app), all().iter().filter(|m| m.ends_with("true")).count()) };
    let change = switch(&app, json!({"connection_id": "managed", "enabled": false}));
    assert_eq!((&change["notice"]["count"], shown()), (&json!(2), (json!(false), ["model-a", "model-b"].map(str::to_owned).to_vec(), 2)), "{change}");
    assert_eq!(all().len(), 5);
    switch(&app, change["undo"].clone());
    assert_eq!(shown(), (json!(true), ["m-1", "m-3", "model-a", "model-b"].map(str::to_owned).to_vec(), 4));
    // Where a connection is off, one model that is turned on comes alone.
    for (connection, model, rest) in [("managed", "m-2", ["model-a", "model-b"]), ("shared", "model-b", ["m-2", ""])] {
        switch(&app, json!({"connection_id": connection, "enabled": false}));
        let id = app.native("model", json!({"command": {"type": "list_profiles", "include_off": true}}))["items"].as_array().unwrap().iter().find(|p| p["model_name"] == model).unwrap()["id"].clone();
        native(json!({"type": "set_availability", "profile_id": id, "enabled": true}));
        let mut left: Vec<_> = rest.iter().filter(|name| !name.is_empty()).map(|name| name.to_string()).chain([model.to_owned()]).collect();
        left.sort();
        assert_eq!((native_models(&app), web_model(&app, connection, model)["endpoint"]["enabled"].clone()), (left, json!(true)));
    }
    native(json!({"type": "set_availability", "connection_id": "managed", "model_ids": ["m-1", "m-3"], "enabled": true}));
    native(json!({"type": "set_availability", "connection_id": "shared", "model_ids": ["model-a"], "enabled": true}));
    // A new name and address from another client.
    let revision = app.web(Method::GET, "/api/model-connections", Value::Null)["connections"].as_array().unwrap().iter()
        .find(|c| c["document"]["connection"]["id"] == "managed").unwrap()["revision"].clone();
    native(json!({"type": "save_connection", "expected_revision": revision, "connection": {"id": "managed", "display_name": "Renamed", "base_url": "http://127.0.0.1:9/v2", "protocols": ["chat_completions"], "provider": "deepseek"}}));
    let endpoint = web_model(&app, "managed", "m-1")["endpoint"].clone();
    assert_eq!((&endpoint["name"], &endpoint["baseURL"]), (&json!("Renamed"), &json!("http://127.0.0.1:9/v2")), "{endpoint}");

    // Several switches in the same moment all count.
    std::thread::scope(|scope| for (connection, model) in [("managed", "m-1"), ("shared", "model-a"), ("managed", "m-2"), ("shared", "model-b"), ("managed", "m-3")] {
        let app = &app;
        scope.spawn(move || switch(app, json!({"connection_id": connection, "model_ids": [model], "enabled": false})));
    });
    assert_eq!(native_models(&app), Vec::<String>::new());
    let change = switch(&app, json!({"connection_id": "managed", "model_ids": ["m-2", "m-1"], "enabled": true}));
    assert_eq!(change["default_model"]["connection_id"], "managed", "{change}");

    for (body, code) in [(json!({"connection_id": "gone", "enabled": false}), 404), (json!({"connection_id": "shared", "model_ids": ["gone"], "enabled": false}), 404),
        (json!({"connection_id": "shared", "model_ids": [], "enabled": false}), 400), (json!({"connection_id": "shared"}), 400)] {
        let answer = app.http.post(format!("{}/api/model-profiles/availability", app.base)).header("Origin", &app.base).json(&body).send().unwrap();
        assert_eq!(answer.status(), code, "{body}");
    }
}

/// A phone saves a model that it types in as a profile of its own, without a connection.
#[test]
fn real_model_of_one_device_is_switched_by_its_profile_e2e() {
    let app = App::new();
    let native = |body: Value| app.native("model", json!({"command": body}));
    let profile = |id: &str| json!({"id": id, "display_name": id.to_uppercase(), "provider": "openai-compatible", "model_name": id, "runtime": "remote",
        "source_json": json!({"schemaVersion": 2, "baseURL": "http://127.0.0.1:9/v1", "endpointID": "typed", "modelEnabled": true, "capabilities": ["chat"],
            "wireProtocol": "chat_completions", "credentialRef": "android-model:1"}).to_string(),
        "parameters_json": "{}", "selected": false, "enabled": true, "revision": 0, "created_at_ms": 1, "updated_at_ms": 1});
    for id in ["first", "second"] { native(json!({"type": "upsert_profile", "profile": profile(id), "expected_revision": 0})); }
    let pinned = || app.native("get_product_setting", json!({"key": "chat.default_model"})).to_string();
    app.native("put_product_setting", json!({"key": "chat.default_model", "value_json": json!({"version": 1, "selection": {"kind": "profile", "profile_id": "first"}}).to_string()}));
    let off = native(json!({"type": "set_availability", "profile_id": "first", "enabled": false}));
    assert_eq!((native_models(&app), &off["notice"]), (vec!["second".to_owned()], &json!({"text": "defaultMoved", "name": "SECOND"})), "{off}");
    assert!(pinned().contains("second"), "{}", pinned());
    let row = || native(json!({"type": "list_profiles"}))["items"].as_array().unwrap().iter().find(|p| p["id"] == "first").unwrap().clone();
    assert!(row()["source_json"].as_str().unwrap().contains("android-model:1"), "{}", row());
    native(off["undo"].clone());
    assert_eq!(native_models(&app), ["first", "second"]);
    assert!(pinned().contains("first"), "{}", pinned());
    // The last one leaves no default, and says so.
    native(json!({"type": "set_availability", "profile_id": "second", "enabled": false}));
    assert_eq!(native(json!({"type": "set_availability", "profile_id": "first", "enabled": false}))["notice"], json!({"text": "defaultNone"}));
}

/// A chat model may also make pictures. Only one that does nothing else is no chat model, and Core says so to every client.
#[test]
fn real_model_that_only_makes_pictures_is_no_chat_model_e2e() {
    let app = App::new();
    let native = |body: Value| app.native("model", json!({"command": body}));
    let profile = |id: &str, can: Value| json!({"id": id, "display_name": id, "provider": "openai-compatible", "model_name": id, "runtime": "remote",
        "source_json": json!({"schemaVersion": 2, "baseURL": "http://127.0.0.1:9/v1", "endpointID": "typed", "modelEnabled": true, "capabilities": ["chat"],
            "wireProtocol": "chat_completions", "executionCapabilities": can}).to_string(),
        "parameters_json": "{}", "selected": false, "enabled": true, "revision": 0, "created_at_ms": 1, "updated_at_ms": 1, "only_media": true});
    for (id, can) in [
        ("talks-and-draws", json!({"toolCalls": true, "imageGeneration": true})), ("gpt-image-1", Value::Null), ("draws", json!({"toolCalls": false, "imageGeneration": true})),
        ("named-like-sora", json!({"toolCalls": true, "videoGeneration": false, "imageGeneration": false})),
    ] { native(json!({"type": "upsert_profile", "profile": profile(id, can), "expected_revision": 0})); }
    let listed = native(json!({"type": "list_profiles"}));
    let only_media: std::collections::BTreeMap<_, _> = listed["items"].as_array().unwrap().iter().map(|p| (p["id"].as_str().unwrap(), p["only_media"] == true)).collect();
    assert_eq!(only_media, [("draws", true), ("gpt-image-1", true), ("named-like-sora", false), ("talks-and-draws", false)].into());
    // The next default is one that can chat.
    app.native("put_product_setting", json!({"key": "chat.default_model", "value_json": json!({"version": 1, "selection": {"kind": "profile", "profile_id": "talks-and-draws"}}).to_string()}));
    let off = native(json!({"type": "set_availability", "profile_id": "talks-and-draws", "enabled": false}));
    assert_eq!(off["notice"], json!({"text": "defaultMoved", "name": "named-like-sora"}), "{off}");
}

/// A connection without models is in no list of the page, so a save there must not remove it.
#[test]
fn real_connection_without_models_survives_a_switch_e2e() {
    let app = App::new();
    app.models_at("http://127.0.0.1:9/v1", [32_000, 64_000]);
    let mut config = nola_app::config::load_active_config(&app.store);
    config.llm.connections.push(nola_app::config::ConnectionConfig { id: "bare".into(), endpoint: "http://127.0.0.1:9/v1".into(), ..Default::default() });
    nola_app::config::save_applied_config(&app.store, &config).unwrap();
    switch(&app, json!({"connection_id": "shared", "model_ids": ["model-a"], "enabled": false}));
    assert!(nola_app::config::load_active_config(&app.store).llm.connections.iter().any(|c| c.id == "bare"));
}

/// A provider that lists its models for one key.
fn provider(key: &'static str, models: &'static [&'static str]) -> String {
    use std::io::{BufRead, BufReader, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || for stream in listener.incoming() {
        let Ok(mut stream) = stream else { return };
        let (mut reader, mut line, mut allowed) = (BufReader::new(stream.try_clone().unwrap()), String::new(), false);
        while reader.read_line(&mut line).is_ok_and(|n| n > 2) {
            allowed |= line.trim().eq_ignore_ascii_case(&format!("authorization: bearer {key}"));
            line.clear();
        }
        let body = json!({"data": models.iter().map(|id| json!({"id": id, "context_length": 200_000})).collect::<Vec<_>>()}).to_string();
        let (status, body) = if allowed { ("200 OK", body) } else { ("401 Unauthorized", "{}".into()) };
        let _ = write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    });
    address
}

/// What a provider offers belongs to the connection, and every client shows the same list of it.
#[test]
fn real_model_list_of_a_connection_is_the_same_everywhere_e2e() {
    let app = App::new();
    let (old, new) = (provider("first", &["model-a", "model-c", "model-b", "model-d"]), provider("second", &["model-a", "model-e"]));
    app.models_at(&old, [32_000, 64_000]);
    let names = |connection: &str| app.web(Method::GET, "/api/model-profiles", Value::Null)["profiles"].as_array().unwrap().iter()
        .filter(|p| p["endpoint"]["id"] == connection).map(|p| (p["modelName"].as_str().unwrap().to_owned(), p["enabled"] == true)).collect::<Vec<_>>();
    let of = |rows: &[(&str, bool)]| rows.iter().map(|(name, on)| (name.to_string(), *on)).collect::<Vec<_>>();
    let refused = |path: &str, body: Value| {
        let answer = app.http.post(format!("{}{path}", app.base)).header("Origin", &app.base).json(&body).send().unwrap();
        (answer.status().as_u16(), answer.json::<Value>().unwrap())
    };
    let replace = |address: &str, name: &str, key: Value| {
        let saved = app.web(Method::GET, "/api/model-profiles", Value::Null);
        let rows: Vec<_> = saved["profiles"].as_array().unwrap().iter().filter(|p| p["endpoint"]["id"] == "shared").collect();
        let mut endpoint = json!({"id": "shared", "name": name, "baseURL": address, "wireProtocol": "chat_completions",
            "models": rows.iter().map(|p| json!({"id": p["id"], "modelName": p["modelName"], "priority": p["priority"], "enabled": p["enabled"], "parameters": p["parameters"]})).collect::<Vec<_>>()});
        endpoint.as_object_mut().unwrap().extend(key.as_object().cloned().unwrap_or_default());
        json!({"expectedRevisions": rows.iter().map(|p| (p["id"].as_str().unwrap().to_owned(), p["revision"].clone())).collect::<serde_json::Map<_, _>>(), "endpoints": [endpoint]})
    };
    const CATALOG: &str = "/api/model-profiles/catalog/replace";

    // The address and its key are one step. What is found stays with the connection, and is off.
    assert!(refused("/api/model-endpoints/shared/discover", json!({})).0 >= 400);
    app.web(Method::POST, CATALOG, replace(&old, "Shared", json!({"apiKey": "first"})));
    assert_eq!(app.web(Method::POST, "/api/model-endpoints/shared/discover", json!({}))["added"], 2);
    let mut found = names("shared");
    found.sort();
    assert_eq!(found, of(&[("model-a", true), ("model-b", true), ("model-c", false), ("model-d", false)]));
    assert_eq!(web_model(&app, "shared", "model-c")["contextWindow"], 200_000);
    assert_eq!(app.web(Method::POST, "/api/model-endpoints/shared/discover", json!({}))["added"], 0);

    // A found model is switched like any other, and nothing moves when it is.
    let order = || names("shared").into_iter().map(|(name, _)| name).collect::<Vec<_>>();
    let before = order();
    switch(&app, json!({"connection_id": "shared", "model_ids": ["model-c"], "enabled": true}));
    assert_eq!(native_models(&app), ["model-a", "model-b", "model-c"]);
    switch(&app, json!({"connection_id": "shared", "model_ids": ["model-a"], "enabled": false}));
    assert_eq!(order(), before);
    switch(&app, json!({"connection_id": "shared", "model_ids": ["model-a"], "enabled": true}));

    // Another server gets no key that belongs to the earlier one.
    let (status, answer) = refused(CATALOG, replace(&new, "Moved", json!({})));
    assert_eq!((status, answer["error"].as_str().or(answer["code"].as_str())), (400, Some("invalid_credential_binding")), "{answer}");
    assert_eq!(web_model(&app, "shared", "model-a")["endpoint"]["name"], "Shared");
    app.web(Method::POST, CATALOG, replace(&new, "Moved", json!({"apiKey": "second"})));
    let moved = web_model(&app, "shared", "model-a")["endpoint"].clone();
    assert_eq!((&moved["name"], &moved["baseURL"]), (&json!("Moved"), &json!(new)));
    assert_eq!(app.web(Method::POST, "/api/model-endpoints/shared/discover", json!({}))["added"], 1);
    assert_eq!((native_models(&app).len(), web_model(&app, "shared", "model-e")["enabled"].clone()), (3, json!(false)));

    // A connection of a native client is on the same page, by its own name, and the Web can change it.
    let connection = |body: Value| app.web(Method::POST, "/api/model-connections", body);
    connection(json!({"type": "save_connection", "api_key": "first", "connection": {"id": "managed", "display_name": "My provider", "base_url": old, "protocols": ["chat_completions"],
        "provider": "deepseek"}}));
    assert_eq!(app.web(Method::POST, "/api/model-endpoints/managed/discover", json!({}))["added"], 4, "{:?}", names("managed"));
    assert_eq!(names("managed"), of(&[("model-a", false), ("model-c", false), ("model-b", false), ("model-d", false)]));
    switch(&app, json!({"connection_id": "managed", "model_ids": ["model-b"], "enabled": true}));
    assert_eq!(names("managed"), of(&[("model-a", false), ("model-c", false), ("model-b", true), ("model-d", false)]));
    let shown = web_model(&app, "managed", "model-b");
    assert_eq!((&shown["connectionId"], &shown["endpoint"]["name"]), (&json!("managed"), &json!("My provider")));
    // A save of the other connections leaves it alone.
    app.web(Method::POST, CATALOG, replace(&new, "Moved again", json!({})));
    assert_eq!(names("managed"), of(&[("model-a", false), ("model-c", false), ("model-b", true), ("model-d", false)]));
    connection(json!({"type": "delete_connection", "connection_id": "managed"}));
    assert_eq!((names("managed").len(), native_models(&app).len()), (0, 3));
}

#[test]
fn real_bot_is_chosen_beside_the_message_field_e2e() {
    let app = App::new();
    app.models_at("http://127.0.0.1:9/v1", [32_000, 64_000]);
    let bot = |name: &str| app.web(Method::POST, "/api/bots", json!({"name": name, "model_override": "draft-b"}))["bot"].clone();
    let (reviewer, writer) = (bot("Reviewer"), bot("Writer"));
    let (reviewer, writer) = (reviewer["id"].as_str().unwrap(), writer["id"].as_str().unwrap());
    let listed = |id: &str| app.native("bot_get", json!({"id": id}))["bot"]["show_in_composer"].clone();
    assert_eq!(listed(reviewer), true);
    app.web(Method::PATCH, &format!("/api/bots/{reviewer}"), json!({"show_in_composer": false}));
    assert_eq!(listed(reviewer), false);
    assert_eq!(app.native("bot_upsert", json!({"id": reviewer, "description": "Reads code"}))["bot"]["show_in_composer"], false);
    let offered = app.native("bots_list", json!({"in_composer": true}))["bots"].as_array().unwrap().iter().map(|bot| bot["name"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(offered, ["Writer"]);

    let header = |id: &str| app.web(Method::GET, &format!("/api/chat/conversations/{id}?header_only=true"), Value::Null);
    let choose = |id: &str, body: Value| app.web(Method::POST, &format!("/api/chat/conversations/{id}/bot"), body);
    let chat = app.web(Method::POST, "/api/chat/conversations", json!({"selectedModelSource": "shared", "selectedModelId": "draft-a", "reasoningEffort": "high"}))["id"].as_str().unwrap().to_owned();
    let home = header(&chat)["workspace_root"].clone();

    // Nothing was said yet: the same conversation becomes one with the Bot, then with another, then with none.
    for (id, name) in [(reviewer, "Reviewer"), (writer, "Writer")] {
        let chosen = choose(&chat, json!({"bot_id": id}));
        assert_eq!((&chosen["conversation_id"], &chosen["created"]), (&json!(chat), &json!(false)));
        let shown = header(&chat);
        assert_eq!((&shown["botId"], &shown["botName"], &shown["title"]), (&json!(id), &json!(name), &json!(name)), "{shown}");
        assert_ne!(shown["workspace_root"], home);
        let control = app.native("conversation_control_get", json!({"conversation_id": chat}));
        assert_eq!((&control["model_override"], &control["reasoning_effort"]), (&json!("draft-b"), &Value::Null), "{control}");
        assert!(nola_app::web_api::conversation_bot_context_block(&app.store, &chat).is_some_and(|block| format!("{block:?}").contains(name)));
    }
    choose(&chat, json!({"bot_id": null}));
    let shown = header(&chat);
    assert_eq!((shown.get("botId").unwrap_or(&Value::Null), &shown["title"], &shown["workspace_root"]), (&Value::Null, &json!(""), &home), "{shown}");

    // With messages the Bot answers in a conversation of its own, and the draft goes along.
    app.http.post(format!("{}/api/chat/conversations/{chat}/messages", app.base)).header("Origin", &app.base)
        .json(&json!({"content": "first", "stream": false})).send().unwrap();
    app.native("conversation_control_patch", json!({"conversation_id": chat, "patch": {"draft_text": "Look at this"}}));
    let made = choose(&chat, json!({"bot_id": writer, "move_draft": true}));
    let other = made["conversation_id"].as_str().unwrap();
    assert!(made["created"] == true && other != chat, "{made}");
    let draft = |id: &str| app.native("conversation_control_get", json!({"conversation_id": id}))["draft_text"].clone();
    assert_eq!((draft(&chat), draft(other)), (json!(""), json!("Look at this")));
    assert_eq!((header(other)["botId"].clone(), header(&chat).get("botId").cloned().unwrap_or_default()), (json!(writer), Value::Null));
    let refused = app.http.post(format!("{}/api/chat/conversations/{chat}/bot", app.base)).header("Origin", &app.base).json(&json!({"bot_id": null})).send().unwrap();
    assert_eq!(refused.status(), 409);
    // Without a conversation the Bot gets a new one.
    assert_eq!(app.native("conversation_choose_bot", json!({"bot_id": writer}))["created"], true);
    app.native("bot_upsert", json!({"id": writer, "enabled": false}));
    let paused = app.http.post(format!("{}/api/chat/conversations/{chat}/bot", app.base)).header("Origin", &app.base).json(&json!({"bot_id": writer})).send().unwrap();
    assert_eq!(paused.status(), 403);
}
