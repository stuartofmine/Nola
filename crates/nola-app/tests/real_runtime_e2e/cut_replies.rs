// SPDX-License-Identifier: AGPL-3.0-only
//! Replies that the output limit cuts: a real nola web and a model service that goes on
//! the way small and large models did it when they were asked to. The reader sees one reply,
//! and the same text is kept.
use super::isolated_conversation_web;
use serde_json::{json, Value};
use std::io::{BufRead, Read, Write};
use std::time::Duration;

const CUT: &str = "length";
const DONE: &str = "stop";
/// The connection ends without a finish.
const BROKEN: &str = "broken";
/// The connection stays open until the reader stops the reply.
const SLOW: &str = "slow";

struct Case { name: &'static str, answers: &'static [(&'static str, &'static str)], kept: &'static str }

const CASES: &[Case] = &[
    Case { name: "block opened again at every cut", answers: &[
        ("Here:\n\n```python\ndef merge(a, b):\n    out = []\n    while a and b:\n        if a[0] <", CUT),
        // The unfinished line and the one before it again, with other spaces.
        ("```python\n  while a and b:\n      if a[0] < b[0]:\n            out.append(a.pop(0))\n        ", CUT),
        // Cut inside the spaces of a line, which then starts again as a whole.
        ("```python\n        else:\n            out.append(b.pop(0))\n", CUT),
        // A bare fence that opens the block again, and not its end.
        ("```\n    return out + a + b\n```\n\nIt is linear.", DONE),
    ], kept: "Here:\n\n```python\ndef merge(a, b):\n    out = []\n    while a and b:\n        if a[0] < b[0]:\n            out.append(a.pop(0))\n        else:\n            out.append(b.pop(0))\n    return out + a + b\n```\n\nIt is linear." },
    Case { name: "only the closing fence is left", answers: &[
        ("```js\nrun();\n```", CUT), ("```", DONE),
    ], kept: "```js\nrun();\n```" },
    Case { name: "nothing is left", answers: &[
        ("```js\nrun();\n```\n", CUT), ("", DONE),
    ], kept: "```js\nrun();\n```\n" },
    Case { name: "the closing fence without its line break", answers: &[
        ("```js\nrun();", CUT), ("```\n\nThat is all.", DONE),
    ], kept: "```js\nrun();\n```\n\nThat is all." },
    Case { name: "the language of a new block", answers: &[
        ("First:\n\n```", CUT), ("json\n{\"a\":", CUT), ("```json\n{\"a\": 1}\n```", DONE),
    ], kept: "First:\n\n```json\n{\"a\": 1}\n```" },
    Case { name: "a new line without its break", answers: &[
        ("```python\nif ready:\n    go()", CUT), ("    stop()\n```", DONE),
    ], kept: "```python\nif ready:\n    go()\n    stop()\n```" },
    Case { name: "lines that really repeat", answers: &[
        ("```js\na(() => {\n  b(() => {\n    c();\n  });", CUT), ("\n});\n```\n\n| a | b |\n|---|---|\n| 0 | 0 |\n", CUT), ("| 0 | 0 |\n", DONE),
    ], kept: "```js\na(() => {\n  b(() => {\n    c();\n  });\n});\n```\n\n| a | b |\n|---|---|\n| 0 | 0 |\n| 0 | 0 |\n" },
    Case { name: "a finished line again", answers: &[
        ("```python\ndef f():\n    \"\"\"\n", CUT), ("    \"\"\"\n    Adds.\n    \"\"\"\n    total = 0\n", CUT), ("    total = 0\n    return total\n```", DONE),
    ], kept: "```python\ndef f():\n    \"\"\"\n    Adds.\n    \"\"\"\n    total = 0\n    return total\n```" },
    Case { name: "equal data", answers: &[
        ("| day | rain | wind |\n|---|---|---|\n| sunny | 0.00 | none |\n", CUT), ("| sunny | 0.00 | none |\n\n```\n0 0 0 0 0 0 0 0\n", CUT), ("0 0 0 0 0 0 0 0\n```", DONE),
    ], kept: "| day | rain | wind |\n|---|---|---|\n| sunny | 0.00 | none |\n| sunny | 0.00 | none |\n\n```\n0 0 0 0 0 0 0 0\n0 0 0 0 0 0 0 0\n```" },
    Case { name: "a table that starts again", answers: &[
        ("| Name | Cost |\n|---|---|\n| merge | n log n |\n| quick | n l", CUT), ("| Name | Cost |\n| --- | --- |\n| merge | n log n |\n| quick | n log n |", DONE),
    ], kept: "| Name | Cost |\n|---|---|\n| merge | n log n |\n| quick | n log n |" },
    Case { name: "words that are said again", answers: &[
        ("西湖在杭州，湖边的断桥最有", CUT), ("断桥最有名气，", CUT), ("冬天也美。", DONE),
    ], kept: "西湖在杭州，湖边的断桥最有名气，冬天也美。" },
    Case { name: "a break in the second part", answers: &[
        ("```python\ndef f():\n    return 1", CUT), ("```python\n    return 1 + 2\n", BROKEN), ("```python\n    return 1 + 2 + 3\n```", DONE),
    ], kept: "```python\ndef f():\n    return 1 + 2 + 3\n```" },
];
const STOPPED: Case = Case { name: "stopped in the second part", answers: &[
    ("```python\ndef f():\n    return 1", CUT), ("```python\n    return 1 + 2\n", SLOW),
], kept: "```python\ndef f():\n    return 1 + 2\n" };

/// Cut every time it is asked to go on.
const ENDLESS: Case = Case { name: "never at its end", answers: &[
    ("one, ", CUT), ("two, ", CUT), ("three, ", CUT), ("four, ", CUT), ("five, ", CUT),
], kept: "one, two, three, four, five, " };

#[test]
fn real_replies_cut_by_the_output_limit_stay_one_reply() {
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().canonicalize().unwrap();
    let repo = home.join("repo");
    std::fs::create_dir(&repo).unwrap();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let models = format!("http://{}/v1", server.local_addr().unwrap());
    let asked = std::sync::Arc::new(std::sync::Mutex::new(std::collections::HashMap::<&str, usize>::new()));
    let counts = asked.clone();
    std::thread::spawn(move || for stream in server.incoming() {
        let (mut stream, asked) = (stream.unwrap(), asked.clone());
        std::thread::spawn(move || {
            let (mut reader, mut length) = (std::io::BufReader::new(stream.try_clone().unwrap()), 0);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 { return; }
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") { length = n.trim().parse().unwrap(); }
                if line == "\r\n" { break; }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let Some(case) = CASES.iter().chain([&STOPPED, &ENDLESS]).find(|case| body.contains(case.name)) else { return };
            let turn = { let mut asked = asked.lock().unwrap(); let n = asked.entry(case.name).or_insert(0); *n += 1; *n - 1 };
            let (text, end) = case.answers.get(turn).copied().unwrap_or(("ASKED TOO OFTEN", DONE));
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n");
            // Three characters at a time, so that fences and spaces arrive in pieces.
            for piece in text.chars().collect::<Vec<_>>().chunks(3) {
                let _ = write!(stream, "data: {}\n\n", json!({"id": "x", "choices": [{"index": 0, "delta": {"content": piece.iter().collect::<String>()}}]}));
                let _ = stream.flush();
            }
            if end == SLOW { std::thread::sleep(Duration::from_secs(20)); }
            if end == CUT || end == DONE { let _ = write!(stream, "data: {}\n\ndata: [DONE]\n\n", json!({"id": "x", "choices": [{"index": 0, "delta": {}, "finish_reason": end}]})); }
        });
    });
    let (_web, http, base) = isolated_conversation_web(&home, &home.join("nola.db"), &repo);
    let post = |path: &str, body: Value| http.post(format!("{base}{path}")).header("Origin", &base).timeout(Duration::from_secs(60)).json(&body).send().unwrap();
    assert!(post("/api/models/config", json!({"connection_id": "m", "endpoint": models, "protocol": "chat_completions", "model": "scripted", "api_key": "x"})).status().is_success());
    let mut wrong = Vec::new();
    for case in CASES.iter().chain([&STOPPED, &ENDLESS]) {
        let made: Value = post("/api/chat/conversations", json!({"title": "cut", "workspace_root": repo})).json().unwrap();
        let id = made["id"].as_str().or_else(|| made["conversation"]["id"].as_str()).unwrap().to_owned();
        let reply = post(&format!("/api/chat/conversations/{id}/messages"), json!({"content": case.name, "expert_dispatch": "main_agent"}));
        let (mut seen, mut stopped) = (String::new(), false);
        for line in std::io::BufReader::new(reply).lines() {
            let Some(event) = line.unwrap().strip_prefix("data: ").and_then(|data| serde_json::from_str::<Value>(data).ok()) else { continue };
            match event["type"].as_str() {
                Some("text_delta") => seen.push_str(event["text"].as_str().or_else(|| event["delta"].as_str()).unwrap()),
                Some("stream_reset") => seen.clear(),
                _ => {}
            }
            if case.name == STOPPED.name && !stopped && seen.ends_with("+ 2\n") {
                stopped = true;
                assert!(post(&format!("/api/chat/conversations/{id}/cancel"), json!({})).status().is_success());
            }
        }
        let rows: Value = http.get(format!("{base}/api/chat/conversations/{id}/messages")).send().unwrap().json().unwrap();
        let reply = rows["messages"].as_array().unwrap().last().unwrap();
        let kept = reply["content"].as_str().unwrap().to_owned();
        // A reply that is still cut in the end says so, and no other does.
        let end = if case.name == ENDLESS.name { json!("output_limit") } else { Value::Null };
        if reply["stop_reason"] != end { wrong.push(format!("{}: {reply:#}", case.name)); }
        let times = counts.lock().unwrap()[case.name];
        if seen != case.kept || kept != case.kept.trim_end() && kept != case.kept || times != case.answers.len() {
            wrong.push(format!("{}\n  asked {times} of {}\n  right {:?}\n  seen  {seen:?}\n  kept  {kept:?}", case.name, case.answers.len(), case.kept));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
