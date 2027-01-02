// SPDX-License-Identifier: AGPL-3.0-only
//! Replies that fail: a real nola web, a model service that answers with errors
//! and an agent program that dies. The reason has to reach the person who asked.
use super::isolated_conversation_web;
use serde_json::{json, Value};
use std::time::Duration;

#[test]
fn real_failed_replies_tell_the_reason_and_passing_ones_are_tried_again() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let repo = home.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let agent = home.join("agent.py");
    std::fs::write(&agent, "#!/usr/bin/env python3\nimport os, sys\nif '--version' in sys.argv: print('2.0.0 (Claude Code)'); sys.exit(0)\nos.kill(os.getpid(), 9)\n").unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();

    // Gateways answer with HTTP 200 and put the error of the provider into the stream.
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let models = format!("http://{}/v1", server.server_addr());
    std::thread::spawn(move || {
        let mut limited = 0;
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let (status, answer) = if body.contains("wrong key") {
                (401, json!({"error": {"message": "Incorrect API key provided.", "code": "invalid_api_key"}}).to_string())
            } else if body.contains("empty purse") {
                (200, "data: {\"error\":{\"message\":\"You exceeded your quota\",\"code\":\"insufficient_quota\"}}\n\n".into())
            } else if body.contains("rush hour") && limited < 2 {
                limited += 1;
                (200, "data: {\"error\":{\"message\":\"Rate limited. Try again in 50ms\",\"code\":429}}\n\n".into())
            } else {
                (200, "data: {\"id\":\"x\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"here it is\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".into())
            };
            let kind = if status == 200 { "text/event-stream" } else { "application/json" };
            let _ = request.respond(tiny_http::Response::from_string(answer).with_status_code(status)
                .with_header(format!("Content-Type: {kind}").parse::<tiny_http::Header>().unwrap()));
        }
    });

    let (_web, http, base) = isolated_conversation_web(&home, &home.join("nola.db"), &repo);
    let send = |method: reqwest::Method, path: &str, locale: &str, body: Value| {
        let res = http.request(method, format!("{base}{path}")).header("Origin", &base).header("Accept-Language", locale)
            .timeout(Duration::from_secs(60)).json(&body).send().unwrap();
        let (status, text) = (res.status(), res.text().unwrap());
        assert!(status.is_success(), "{path}: {status} {text}");
        text
    };
    send(reqwest::Method::PUT, "/api/execution-backends/claude_code/profile", "en", json!({"custom_binary_path": agent}));
    send(reqwest::Method::POST, "/api/models/config", "en", json!({"connection_id": "m", "endpoint": models, "protocol": "chat_completions", "model": "scripted", "api_key": "x"}));

    let ask = |text: &str, locale: &str, extra: Value| -> (String, Vec<Value>) {
        let made: Value = serde_json::from_str(&send(reqwest::Method::POST, "/api/chat/conversations", locale, json!({"title": text, "workspace_root": repo}))).unwrap();
        let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned();
        let mut message = json!({"content": text, "expert_dispatch": "main_agent"});
        message.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap_or_default());
        let events = send(reqwest::Method::POST, &format!("/api/chat/conversations/{id}/messages"), locale, message)
            .lines().filter_map(|line| serde_json::from_str(line.strip_prefix("data: ")?).ok()).collect();
        (id, events)
    };
    let kind = |events: &[Value], kind: &str| events.iter().filter(|e| e["type"] == kind).cloned().collect::<Vec<_>>();
    for (text, locale, extra, code, reason) in [
        ("wrong key", "zh-CN", json!({}), "unauthorized", "身份验证失败（HTTP 401）：Incorrect API key provided. [invalid_api_key]。请检查 API 密钥或重新登录。"),
        ("wrong key", "de", json!({}), "unauthorized", "Anmeldung fehlgeschlagen (HTTP 401): Incorrect API key provided. [invalid_api_key]. Prüfe den API-Schlüssel oder melde dich erneut an."),
        ("empty purse", "zh-TW", json!({}), "rate_limited", "請求過於頻繁或額度已用完（HTTP 429）：You exceeded your quota [insufficient_quota]。請稍後重試，或檢查服務商的額度和方案。"),
        #[cfg(unix)]
        ("die", "ja", json!({"execution_backend": "claude_code"}), "agent_failed", "Claude Code が予期せず終了しました（シグナル 9）。"),
    ] {
        let (id, events) = ask(text, locale, extra);
        let failed = kind(&events, "error");
        assert_eq!(failed.len(), 1, "{text}: {events:#?}");
        assert_eq!((failed[0]["code"].as_str(), failed[0]["message"].as_str()), (Some(code), Some(reason)));
        assert!(kind(&events, "status_notice").is_empty(), "a spent quota or a wrong key does not come back by waiting");
        // The same words after a reload. The list of chats is kept for every language, so it shows the question.
        let snapshot = send(reqwest::Method::GET, &format!("/api/chat/conversations/{id}/runtime-snapshot"), locale, Value::Null);
        assert!(snapshot.contains(reason), "{snapshot}");
        let listed = send(reqwest::Method::GET, "/api/chat/conversations", locale, Value::Null);
        let listed: Value = serde_json::from_str(&listed).unwrap();
        let row = listed["conversations"].as_array().unwrap().iter().find(|row| row["id"] == id).unwrap();
        assert_eq!(row["preview"], text, "{row}");
    }
    let (_, events) = ask("rush hour", "zh-CN", json!({}));
    assert!(kind(&events, "error").is_empty(), "{events:#?}");
    assert_eq!(kind(&events, "status_notice").len(), 2, "{events:#?}");
    assert!(events.iter().any(|e| e.to_string().contains("here it is")), "{events:#?}");
}

#[test]
fn a_reply_that_breaks_off_is_asked_for_again_and_never_gets_shorter_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let repo = home.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let models = format!("http://{}/v1", server.server_addr());
    std::thread::spawn(move || {
        let mut asked = std::collections::HashMap::new();
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let case = ["recovers", "stays broken"].into_iter().find(|case| body.contains(case)).unwrap_or("");
            let count = asked.entry(case).or_insert(0);
            *count += 1;
            // Without a finish and a [DONE], the connection was cut.
            let (text, whole) = match (case, *count) {
                ("recovers", 1) | ("stays broken", 1) => ("The first half of it", false),
                ("recovers", 2) | ("stays broken", _) => ("The first", false),
                _ => ("The first half of it and the rest.", true),
            };
            let mut answer: String = text.split_inclusive(' ').map(|word| format!("data: {}\n\n", json!({"id": "x", "choices": [{"index": 0, "delta": {"content": word}}]}))).collect();
            if whole { answer += "data: {\"id\":\"x\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"; }
            let _ = request.respond(tiny_http::Response::from_string(answer).with_header("Content-Type: text/event-stream".parse::<tiny_http::Header>().unwrap()));
        }
    });
    let (_web, http, base) = isolated_conversation_web(&home, &home.join("nola.db"), &repo);
    let post = |path: &str, body: Value| {
        let res = http.post(format!("{base}{path}")).header("Origin", &base).timeout(Duration::from_secs(60)).json(&body).send().unwrap();
        assert!(res.status().is_success(), "{path}");
        res.text().unwrap()
    };
    post("/api/models/config", json!({"connection_id": "m", "endpoint": models, "protocol": "chat_completions", "model": "scripted", "api_key": "x"}));
    for (case, versions, saved) in [
        ("recovers", &["The first half of it", "The first half of it and the rest."][..], "The first half of it and the rest."),
        ("stays broken", &["The first half of it"], "The first half of it"),
    ] {
        let made: Value = serde_json::from_str(&post("/api/chat/conversations", json!({"title": case, "workspace_root": repo}))).unwrap();
        let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned();
        let events: Vec<Value> = post(&format!("/api/chat/conversations/{id}/messages"), json!({"content": case, "expert_dispatch": "main_agent"}))
            .lines().filter_map(|line| serde_json::from_str(line.strip_prefix("data: ")?).ok()).collect();
        let mut seen = vec![String::new()];
        for event in &events {
            match event["type"].as_str() {
                Some("stream_reset") => seen.push(String::new()),
                Some("text_delta") => seen.last_mut().unwrap().push_str(event["text"].as_str().or_else(|| event["delta"].as_str()).unwrap()),
                _ => {}
            }
        }
        assert_eq!(seen, versions, "{case}: {events:#?}");
        assert_eq!(events.iter().any(|e| e["type"] == "error"), case == "stays broken", "{events:#?}");
        let rows = http.get(format!("{base}/api/chat/conversations/{id}/messages")).send().unwrap().text().unwrap();
        assert!(rows.contains(&format!("\"{saved}\"")), "{case}: {rows}");
    }
}
