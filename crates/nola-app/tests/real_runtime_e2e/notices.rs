// SPDX-License-Identifier: AGPL-3.0-only
//! What the person hears about while they look elsewhere: a real nola web, a model service and a
//! second program on the same database, as the Mac app is.
use super::shared_state::App;
use reqwest::Method;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// A model that does what the last messages of the person say.
fn obedient_model() -> String {
    let server = std::sync::Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let address = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    for _ in 0..4 {
        let server = server.clone();
        std::thread::spawn(move || for mut request in server.incoming_requests() {
            let body: Value = serde_json::from_reader(request.as_reader()).unwrap_or_default();
            let rows = body["messages"].as_array().cloned().unwrap_or_default();
            let asked = rows.iter().rfind(|row| row["role"] == "user").map(|row| row["content"].to_string()).unwrap_or_default();
            let first = rows.last().is_some_and(|row| row["role"] == "user");
            let call = |name: &str, args: Value| (200, json!({"tool_calls": [{"index": 0, "id": nola_types::new_id(), "type": "function",
                "function": {"name": name, "arguments": args.to_string()}}]}), "tool_calls");
            let (status, delta, end) = if asked.contains("remove it") && first {
                call("bash", json!({"command": "rm -rf old"}))
            } else if asked.contains("ask me") && first {
                call("request_user_input", json!({"question": "Which **colour**?", "options": ["red", "blue"]}))
            // A message without a reply goes out again with the next one.
            } else if asked.contains("no key") && !asked.contains("hello") {
                (401, json!({}), "")
            } else if asked.contains("long work") {
                std::thread::sleep(Duration::from_millis(5_300));
                (200, json!({"content": "Done."}), "stop")
            } else {
                (200, json!({"content": "Done."}), "stop")
            };
            let (kind, text) = if status == 200 {
                ("text/event-stream", format!("data: {}\n\ndata: [DONE]\n\n", json!({"choices": [{"index": 0, "delta": delta, "finish_reason": end}]})))
            } else {
                ("application/json", json!({"error": {"message": "Incorrect API key provided."}}).to_string())
            };
            let _ = request.respond(tiny_http::Response::from_string(text).with_status_code(status)
                .with_header(format!("Content-Type: {kind}").parse::<tiny_http::Header>().unwrap()));
        });
    }
    address
}

fn lines(items: &Value) -> Vec<String> {
    items.as_array().unwrap().iter().map(|n| format!("{} | {}", n["title"].as_str().unwrap(), n["body"].as_str().unwrap())).collect()
}

#[test]
fn real_notices_come_from_core_and_go_when_they_are_settled_e2e() {
    let app = App::new();
    app.models_at(&obedient_model(), [32_000, 64_000]);
    let chat = |title: &str| app.web(Method::POST, "/api/chat/conversations", json!({"title": title}))["conversationId"].as_str().unwrap().to_owned();
    // Returns when the reply is over, as the page of this chat does.
    let say = |id: &str, text: &str| app.http.post(format!("{}/api/chat/conversations/{id}/messages", app.base)).header("Origin", &app.base)
        .header("Accept-Language", "zh-CN").timeout(Duration::from_secs(60))
        .json(&json!({"content": text, "permission_profile": "cautious", "expert_dispatch": "main_agent"})).send().unwrap().text().unwrap();
    let prefer = |patch: Value| { app.web(Method::PATCH, "/api/notifications/preferences", patch); };
    let unread = |locale: &str| app.web(Method::GET, &format!("/api/notifications?unread_only=1&locale={locale}"), Value::Null)["items"].clone();
    // Another program on the same database, for example the Mac app.
    let take = |since: &Value, more: Value| {
        let mut args = json!({"since_ms": since, "locale": "zh-Hans"});
        args.as_object_mut().unwrap().extend(more.as_object().cloned().unwrap());
        app.native("notifications_take", args)
    };
    let until = |ready: &dyn Fn() -> bool, what: &str| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ready() { assert!(Instant::now() < deadline, "{what}"); std::thread::sleep(Duration::from_millis(40)); }
    };
    let waiting = |id: &str| app.web(Method::GET, &format!("/api/chat/conversations/{id}/runtime-snapshot"), Value::Null)["pending_interactions"][0].clone();
    // More alerts in one minute than a person would like.
    prefer(json!({"max_alerts_per_minute": 20, "long_task_threshold_secs": 5}));
    let start = take(&Value::Null, json!({}));
    assert_eq!((&start["alerts"], &start["unread_count"]), (&json!([]), &json!(0)));

    // A chat asks for permission. The notice goes as soon as it has an answer.
    let clean = chat("Clean up");
    let (mut seen, mut id) = (Value::Null, String::new());
    std::thread::scope(|scope| {
        let reply = scope.spawn(|| say(&clean, "remove it"));
        until(&|| unread("en") != json!([]), "nobody was told that a chat waits");
        assert_eq!(lines(&unread("en")), ["Permission confirmation needed | \"Clean up\" is waiting for your approval: Run command · rm -rf old"]);
        let news = take(&start["until_ms"], json!({}));
        assert_eq!(lines(&news["alerts"]), ["需要你的权限确认 | 「Clean up」正在等待你的审批：运行命令 · rm -rf old"]);
        let alert = &news["alerts"][0];
        assert_eq!((&alert["sound"], &alert["conversation_id"], &alert["opens"]), (&json!(true), &json!(clean), &json!("conversation")));
        id = alert["id"].as_str().unwrap().to_owned();
        seen = news["until_ms"].clone();
        // Each client hears of it once.
        assert_eq!(take(&seen, json!({"showing": [id]})), json!({"alerts": [], "withdrawn": [], "until_ms": seen, "unread_count": 1, "badge": 1}));
        // The list of what needs the person names it once.
        let activity = app.web(Method::POST, "/api/activity", json!({"locale": "en", "limit": 40}));
        assert_eq!(activity["entries"].as_array().unwrap().iter().filter(|row| row["needs_response"] == true).count(), 1, "{activity:#}");
        let request = waiting(&clean)["request_id"].clone();
        app.web(Method::POST, &format!("/api/chat/conversations/{clean}/permission"), json!({"request_id": request, "allow": false}));
        reply.join().unwrap();
    });
    until(&|| unread("en") == json!([]), "a settled question stayed");
    assert_eq!(take(&seen, json!({"showing": [id]}))["withdrawn"], json!([id]));

    // A question, while the chat is in front of the person: no alert, and nothing to read later.
    let colour = chat("Paint");
    std::thread::scope(|scope| {
        let reply = scope.spawn(|| say(&colour, "ask me"));
        until(&|| unread("zh-CN") != json!([]), "nobody was told of a question");
        assert_eq!(lines(&unread("zh-CN")), ["Nola 等待你的回答 | 「Paint」需要你补充信息：Which colour?"]);
        assert_eq!(take(&seen, json!({"shown_conversation_id": colour}))["alerts"], json!([]));
        assert_eq!(unread("en"), json!([]));
        let request = waiting(&colour)["request_id"].clone();
        app.web(Method::POST, &format!("/api/chat/conversations/{colour}/user-input"), json!({"request_id": request, "answer": "blue"}));
        reply.join().unwrap();
    });
    // A reply that came at once is no news.
    assert_eq!(unread("en"), json!([]));

    // Long work only adds to the list, until the person wants to hear of it.
    let work = chat("Report");
    say(&work, "long work");
    assert_eq!(lines(&unread("en")), ["Background task completed | \"Report\" has finished."]);
    let news = take(&seen, json!({}));
    assert_eq!((&news["alerts"], &news["unread_count"], &news["badge"]), (&json!([]), &json!(1), &json!(0)));
    prefer(json!({"tiers": {"digest": true}}));
    say(&work, "long work");
    let news = take(&seen, json!({}));
    assert_eq!((lines(&news["alerts"]), &news["alerts"][0]["sound"]), (vec!["后台任务已完成 | 「Report」已完成处理。".to_owned()], &json!(false)));
    seen = news["until_ms"].clone();

    // A failure says why. The next message in the chat answers it.
    say(&work, "no key");
    let news = take(&seen, json!({}));
    let told = lines(&news["alerts"]);
    assert!(told.len() == 1 && told[0].starts_with("后台任务执行失败 | 「Report」执行出错：") && told[0].contains("Incorrect API key"), "{told:?}");
    seen = news["until_ms"].clone();
    say(&work, "hello");
    assert_eq!(unread("en"), json!([]));

    // At night only what waits for an answer shows up, without a sound. The rest is in the list.
    let hour = chrono::Timelike::hour(&chrono::Local::now());
    prefer(json!({"quiet_hours": {"enabled": true, "start_hour": (hour + 23) % 24, "end_hour": (hour + 2) % 24}}));
    say(&work, "no key");
    assert_eq!((take(&seen, json!({}))["alerts"].clone(), unread("en").as_array().unwrap().len()), (json!([]), 1));
    std::thread::scope(|scope| {
        let reply = scope.spawn(|| say(&clean, "remove it"));
        until(&|| unread("en").as_array().unwrap().len() == 2, "nobody was told that a chat waits");
        let news = take(&seen, json!({}));
        assert_eq!((news["alerts"].as_array().unwrap().len(), &news["alerts"][0]["kind"], &news["alerts"][0]["sound"]), (1, &json!("approval_required"), &json!(false)));
        // Stopping the turn answers it as well.
        app.web(Method::POST, &format!("/api/chat/conversations/{clean}/cancel"), json!({}));
        reply.join().unwrap();
    });
    until(&|| unread("en").as_array().unwrap().len() == 1, "the question of a stopped turn stayed");
}
