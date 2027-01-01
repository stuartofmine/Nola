// SPDX-License-Identifier: AGPL-3.0-only
//! Full-stack real-subprocess CLI & real-PTY TUI end-to-end tests for the compiled `nola` binary.
//!
//! Every test runs against isolated temporary directories (`HOME`, `NOLA_HOME`, `NOLA_DB_PATH`,
//! `--db`, `--project`) and NEVER touches `~/.nola` or `~/Library/Application Support/Nola`.

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tempfile::TempDir;

const NOLA_BIN: &str = env!("CARGO_BIN_EXE_nola");

// ============================================================================
// Isolated Subprocess Harness
// ============================================================================

struct IsolatedEnv {
    _root: TempDir,
    home: PathBuf,
    workspace: PathBuf,
    db_path: PathBuf,
}

impl IsolatedEnv {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("create tempdir");
        let home = root.path().join("home");
        let workspace = root.path().join("workspace");
        let db_path = root.path().join("state").join("nola-test.db");
        fs::create_dir_all(&home).expect("create home");
        fs::create_dir_all(&workspace).expect("create workspace");
        fs::create_dir_all(db_path.parent().unwrap()).expect("create state dir");
        Self {
            _root: root,
            home,
            workspace,
            db_path,
        }
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(NOLA_BIN);
        c.current_dir(&self.workspace)
            .env("HOME", &self.home)
            .env("NOLA_HOME", &self.home)
            .env("NOLA_DB_PATH", &self.db_path)
            .env("LANG", "en_US.UTF-8")
            .env("LC_ALL", "en_US.UTF-8")
            .env_remove("NOLA_MAC_APP_SUPPORT")
            .env_remove("NOLA_VAULT_PATH")
            .env_remove("NOLA_LLM_ENDPOINT")
            .env_remove("NOLA_LLM_MODEL")
            .env_remove("NOLA_LLM_PROTOCOL")
            .env_remove("NOLA_API_KEY")
            .env_remove("OPENAI_API_KEY")
            .env_remove("NOLA_PERMISSION_PROFILE")
            .env_remove("NOLA_BENCHMARK_TOKEN")
            .env_remove("NOLA_LANG")
            .stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        let mut c = self.cmd();
        c.arg("--db")
            .arg(&self.db_path)
            .arg("--project")
            .arg(&self.workspace)
            .args(args);
        c.output().expect("spawn nola subprocess")
    }

    fn run_ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert!(
            out.status.success(),
            "nola {:?} failed (status={:?})\nstdout:\n{}\nstderr:\n{}",
            args,
            out.status.code(),
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    fn run_json(&self, args: &[&str]) -> Value {
        let stdout = self.run_ok(args);
        serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
            panic!(
                "failed to parse JSON from `nola {:?}`: {e}\nraw stdout:\n{stdout}",
                args
            )
        })
    }

    fn write_and_apply_mock_config(&self, endpoint_v1: &str) -> PathBuf {
        let cfg_path = self.workspace.join("nola-e2e-config.jsonc");
        let cfg_text = format!(
            r#"{{
  // E2E mock model configuration
  "llm": {{
    "default_model": {{
      "connection": "mock_local",
      "model": "mock-reasoner-7b",
    }},
    "connections": [
      {{
        "id": "mock_local",
        "endpoint": "{endpoint_v1}",
        "protocol": "chat_completions",
        "api_key": "sk-local-test-key",
        "models": [
          {{
            "id": "mock-reasoner-7b",
            "context_window": 131072,
            "max_output_tokens": 4096,
            "capabilities": {{
              "tool_calls": true,
              "reasoning": true,
              "sampling_parameters": true
            }}
          }}
        ]
      }}
    ]
  }}
}}"#
        );
        fs::write(&cfg_path, cfg_text).expect("write mock config");
        let applied = self.run_json(&["config", "apply", cfg_path.to_str().unwrap()]);
        assert_eq!(applied["ok"], true);
        assert_eq!(applied["applied"], true);
        cfg_path
    }
}

// ============================================================================
// Local Mock OpenAI + llama.cpp `/v1/models` + `/props` + SSE Server
// ============================================================================

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    url: String,
    body: Option<Value>,
}

#[derive(Debug, Clone)]
enum MockSseTurn {
    Text {
        reasoning: Option<String>,
        text: String,
    },
    ToolCall {
        call_id: String,
        name: String,
        arguments: Value,
    },
    /// Arrives a few characters at a time, like a real model.
    LiveText(String),
    /// The exact bytes of a reply, for a provider that misbehaves.
    Raw(String),
    HttpError {
        status: u16,
        body: String,
    },
}

struct MockLlmServer {
    base_url: String,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    turns: Arc<Mutex<VecDeque<MockSseTurn>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl MockLlmServer {
    fn start() -> Self {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("bind mock http server");
        let addr = server.server_addr().to_ip().expect("tcp addr");
        let base_url = format!("http://127.0.0.1:{}", addr.port());
        let captured = Arc::new(Mutex::new(Vec::<CapturedRequest>::new()));
        let turns = Arc::new(Mutex::new(VecDeque::<MockSseTurn>::new()));
        let shutdown = Arc::new(AtomicBool::new(false));

        let cap_bg = Arc::clone(&captured);
        let turns_bg = Arc::clone(&turns);
        let shut_bg = Arc::clone(&shutdown);

        let handle = thread::spawn(move || {
            while !shut_bg.load(Ordering::Relaxed) {
                let Ok(Some(mut req)) = server.recv_timeout(Duration::from_millis(50)) else {
                    continue;
                };
                let method = req.method().as_str().to_string();
                let url = req.url().to_string();
                let mut raw_body = String::new();
                let _ = req.as_reader().read_to_string(&mut raw_body);
                let body_json = if raw_body.trim().is_empty() {
                    None
                } else {
                    serde_json::from_str::<Value>(&raw_body).ok()
                };
                cap_bg.lock().unwrap().push(CapturedRequest {
                    method: method.clone(),
                    url: url.clone(),
                    body: body_json,
                });

                match (method.as_str(), url.as_str()) {
                    ("GET", "/v1/models") => {
                        let payload = json!({
                            "object": "list",
                            "data": [
                                {
                                    "id": "mock-reasoner-7b",
                                    "object": "model",
                                    "display_name": "Mock Reasoner 7B",
                                    "context_length": 131072
                                },
                                {
                                    "id": "mock-coder-14b",
                                    "object": "model",
                                    "display_name": "Mock Coder 14B",
                                    "context_length": 262144
                                }
                            ]
                        });
                        let resp = tiny_http::Response::from_string(payload.to_string())
                            .with_status_code(200)
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Content-Type"[..],
                                    &b"application/json"[..],
                                )
                                .unwrap(),
                            );
                        let _ = req.respond(resp);
                    }
                    ("GET", "/props") => {
                        let payload = json!({
                            "model_alias": "mock-reasoner-7b",
                            "default_generation_settings": {
                                "n_ctx": 131072
                            },
                            "chat_template_caps": {
                                "supports_tools": true,
                                "supports_reasoning": true
                            }
                        });
                        let resp = tiny_http::Response::from_string(payload.to_string())
                            .with_status_code(200)
                            .with_header(
                                tiny_http::Header::from_bytes(
                                    &b"Content-Type"[..],
                                    &b"application/json"[..],
                                )
                                .unwrap(),
                            );
                        let _ = req.respond(resp);
                    }
                    ("POST", "/v1/chat/completions") => {
                        let next_turn =
                            turns_bg
                                .lock()
                                .unwrap()
                                .pop_front()
                                .unwrap_or(MockSseTurn::Text {
                                    reasoning: None,
                                    text: "Default mock reply.".into(),
                                });
                        if let MockSseTurn::HttpError { status, body } = next_turn {
                            let resp = tiny_http::Response::from_string(body)
                                .with_status_code(status)
                                .with_header(
                                    tiny_http::Header::from_bytes(
                                        &b"Content-Type"[..],
                                        &b"application/json"[..],
                                    )
                                    .unwrap(),
                                );
                            let _ = req.respond(resp);
                        } else if let MockSseTurn::LiveText(text) = &next_turn {
                            stream_live_text(req, text);
                        } else {
                            let sse = render_openai_sse_turn(&next_turn);
                            let resp = tiny_http::Response::from_string(sse)
                                .with_status_code(200)
                                .with_header(
                                    tiny_http::Header::from_bytes(
                                        &b"Content-Type"[..],
                                        &b"text/event-stream"[..],
                                    )
                                    .unwrap(),
                                );
                            let _ = req.respond(resp);
                        }
                    }
                    _ => {
                        let resp = tiny_http::Response::from_string(
                            json!({"error": "not_found", "path": url}).to_string(),
                        )
                        .with_status_code(404);
                        let _ = req.respond(resp);
                    }
                }
            }
        });

        Self {
            base_url,
            captured,
            turns,
            shutdown,
            handle: Some(handle),
        }
    }

    fn v1_endpoint(&self) -> String {
        format!("{}/v1", self.base_url)
    }

    fn push_turn(&self, turn: MockSseTurn) {
        self.turns.lock().unwrap().push_back(turn);
    }

    fn captured_requests(&self) -> Vec<CapturedRequest> {
        self.captured.lock().unwrap().clone()
    }

    fn chat_requests(&self) -> Vec<CapturedRequest> {
        self.captured
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r.method == "POST" && r.url == "/v1/chat/completions")
            .cloned()
            .collect()
    }
}

impl Drop for MockLlmServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn stream_live_text(req: tiny_http::Request, text: &str) {
    let mut out = req.into_writer();
    let mut send = |chunk: String| {
        out.write_all(chunk.as_bytes()).and_then(|()| out.flush()).is_ok()
    };
    let delta = |delta: Value, finish: Value| {
        format!("data: {}\n\n", json!({"id": "live", "object": "chat.completion.chunk",
            "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}))
    };
    if !send("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n".into()) {
        return;
    }
    let chars: Vec<char> = text.chars().collect();
    for piece in chars.chunks(3) {
        if !send(delta(json!({"content": piece.iter().collect::<String>()}), Value::Null)) {
            return;
        }
        thread::sleep(Duration::from_millis(15));
    }
    let _ = send(delta(json!({}), json!("stop")));
    let _ = send("data: [DONE]\n\n".into());
}

fn render_openai_sse_turn(turn: &MockSseTurn) -> String {
    let mut out = String::new();
    match turn {
        MockSseTurn::Text { reasoning, text } => {
            if let Some(r) = reasoning {
                let chunk = json!({
                    "id": "chatcmpl-mock-1",
                    "object": "chat.completion.chunk",
                    "choices": [{
                        "index": 0,
                        "delta": { "role": "assistant", "reasoning_content": r },
                        "finish_reason": Value::Null
                    }]
                });
                out.push_str(&format!("data: {chunk}\n\n"));
            }
            let chunk = json!({
                "id": "chatcmpl-mock-1",
                "object": "chat.completion.chunk",
                "choices": [{
                    "index": 0,
                    "delta": { "role": "assistant", "content": text },
                    "finish_reason": Value::Null
                }]
            });
            out.push_str(&format!("data: {chunk}\n\n"));
            let end_chunk = json!({
                "id": "chatcmpl-mock-1",
                "object": "chat.completion.chunk",
                "choices": [{
                    "index": 0,
                    "delta": {},
                    "finish_reason": "stop"
                }],
                "usage": {
                    "prompt_tokens": 120,
                    "completion_tokens": 24,
                    "total_tokens": 144
                }
            });
            out.push_str(&format!("data: {end_chunk}\n\n"));
        }
        MockSseTurn::ToolCall {
            call_id,
            name,
            arguments,
        } => {
            let args_str = serde_json::to_string(arguments).unwrap();
            let chunk = json!({
                "id": "chatcmpl-mock-tc",
                "object": "chat.completion.chunk",
                "choices": [{
                    "index": 0,
                    "delta": {
                        "role": "assistant",
                        "tool_calls": [{
                            "index": 0,
                            "id": call_id,
                            "type": "function",
                            "function": {
                                "name": name,
                                "arguments": args_str
                            }
                        }]
                    },
                    "finish_reason": Value::Null
                }]
            });
            out.push_str(&format!("data: {chunk}\n\n"));
            let end_chunk = json!({
                "id": "chatcmpl-mock-tc",
                "object": "chat.completion.chunk",
                "choices": [{
                    "index": 0,
                    "delta": {},
                    "finish_reason": "tool_calls"
                }],
                "usage": {
                    "prompt_tokens": 140,
                    "completion_tokens": 30,
                    "total_tokens": 170
                }
            });
            out.push_str(&format!("data: {end_chunk}\n\n"));
        }
        MockSseTurn::Raw(body) => return body.clone(),
        MockSseTurn::HttpError { .. } | MockSseTurn::LiveText(_) => {}
    }
    out.push_str("data: [DONE]\n\n");
    out
}

// ============================================================================
// 1. CLI Version, Config, and Model Discovery E2E
// ============================================================================

#[test]
fn cli_version_config_and_model_discovery_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();

    // `nola version` (plain text) & `nola version --json` (DB-free)
    let ver_text = env.run_ok(&["version"]);
    assert!(
        ver_text.trim().starts_with("nola "),
        "unexpected `nola version` output: {ver_text}"
    );
    let ver_json = env.run_json(&["version", "--json"]);
    assert_eq!(ver_json["name"], "nola");
    assert_eq!(ver_json["version"], env!("CARGO_PKG_VERSION"));
    assert!(ver_json["protocol_version"].as_u64().unwrap_or(0) >= 1);

    let unconfigured = env.run(&["run", "--no-tools", "Hello"]);
    assert!(!unconfigured.status.success());
    assert!(String::from_utf8_lossy(&unconfigured.stderr).contains("nola config edit"));

    // `nola config example` -> valid JSONC template
    let example = env.run_ok(&["config", "example"]);
    assert!(
        example.contains("default_model") && example.contains("connections"),
        "config example missing expected keys: {example}"
    );

    // Write example-derived JSONC config pointing to our mock HTTP server and validate with `nola config check`
    let cfg_path = env.workspace.join("config.jsonc");
    let cfg_body = format!(
        r#"{{
  // JSONC comment should be stripped cleanly
  "llm": {{
    "default_model": {{
      "connection": "local_mock",
      "model": "mock-reasoner-7b",
    }},
    "connections": [
      {{
        "id": "local_mock",
        "endpoint": "{}/v1",
        "protocol": "chat_completions",
        "api_key": "sk-secret-value-should-redact",
        "models": [
          {{ "id": "mock-reasoner-7b", "context_window": 131072 }}
        ],
      }},
    ],
  }},
}}"#,
        mock.base_url
    );
    fs::write(&cfg_path, cfg_body).expect("write config.jsonc");

    let check_res = env.run_json(&["config", "check", cfg_path.to_str().unwrap()]);
    assert_eq!(check_res["ok"], true);
    assert_eq!(check_res["valid"], true);
    assert_eq!(check_res["connections"], 1);

    // Dry-run and real apply
    let dry_res = env.run_json(&["config", "apply", "--dry-run", cfg_path.to_str().unwrap()]);
    assert_eq!(dry_res["ok"], true);
    assert_eq!(dry_res["dry_run"], true);
    assert_eq!(dry_res["applied"], false);

    let apply_res = env.run_json(&["config", "apply", cfg_path.to_str().unwrap()]);
    assert_eq!(apply_res["ok"], true);
    assert_eq!(apply_res["applied"], true);
    assert_eq!(apply_res["connection"], "local_mock");
    assert_eq!(apply_res["model"], "mock-reasoner-7b");

    // Separate subprocess invocations verify SQLite persistence: `nola model connections` & `nola model list`
    let conns = env.run_json(&["model", "connections"]);
    let conn_arr = conns["connections"].as_array().expect("connections array");
    assert_eq!(conn_arr.len(), 1);
    assert_eq!(conn_arr[0]["id"], "local_mock");
    assert!(
        !conns.to_string().contains("sk-secret-value-should-redact"),
        "model connections leaked raw API key!"
    );

    let listed = env.run_json(&["model", "list"]);
    assert_eq!(listed["default_model"]["connection"], "local_mock");
    assert_eq!(listed["default_model"]["model"], "mock-reasoner-7b");

    // Verify mock `/props` is healthy (llama.cpp capability probe endpoint)
    let props_resp: Value = reqwest::blocking::Client::builder()
        .no_proxy()
        .build()
        .unwrap()
        .get(format!("{}/props", mock.base_url))
        .send()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(props_resp["default_generation_settings"]["n_ctx"], 131072);

    // `nola model discover` against mock `/v1/models` + `--save` persistence across invocations
    let disc = env.run_json(&["model", "discover", "local_mock"]);
    assert_eq!(disc["ok"], true);
    assert_eq!(disc["saved"], false);
    assert_eq!(disc["count"], 2);
    let ids: Vec<&str> = disc["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert!(ids.contains(&"mock-reasoner-7b"));
    assert!(ids.contains(&"mock-coder-14b"));

    let disc_save = env.run_json(&["model", "discover", "local_mock", "--save"]);
    assert_eq!(disc_save["ok"], true);
    assert_eq!(disc_save["saved"], true);

    // Fresh invocation of `nola model list` must show `mock-coder-14b` persisted in SQLite!
    let listed_after = env.run_json(&["model", "list"]);
    let persisted_ids: Vec<&str> = listed_after["connections"][0]["models"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|m| m["id"].as_str())
        .collect();
    assert!(
        persisted_ids.contains(&"mock-coder-14b"),
        "discovered model did not persist to SQLite: {persisted_ids:?}"
    );
    assert!(mock
        .captured_requests()
        .iter()
        .any(|r| r.method == "GET" && r.url == "/v1/models"));
}

// ============================================================================
// 2. CLI Memory, Skills, MCP, Goal, Room, Scheduler Persistence E2E
// ============================================================================

#[test]
fn cli_memory_skills_mcp_goal_room_scheduler_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();

    // --- Memory CRUD across separate subprocess invocations ---
    let created = env.run_json(&[
        "memory",
        "create",
        "--id",
        "mem-e2e-1",
        "--title",
        "Storage Baseline",
        "--content",
        "Nola v2 uses SQLite WAL user_version=2",
        "--kind",
        "decision",
        "--scope",
        "workspace",
        "--tags",
        "sqlite,architecture",
    ]);
    assert_eq!(created["record"]["id"], "mem-e2e-1");

    let list1 = env.run_json(&["memory", "list"]);
    let recs1 = list1["records"].as_array().expect("memory records array");
    assert_eq!(recs1.len(), 1);
    assert_eq!(recs1[0]["id"], "mem-e2e-1");
    assert!(recs1[0]["content"]
        .as_str()
        .unwrap_or("")
        .contains("user_version=2"));

    let revised = env.run_json(&[
        "memory",
        "revise",
        "mem-e2e-1",
        "--title",
        "Storage Baseline v2",
        "--content",
        "Nola v2 uses SQLite WAL user_version=2 + FTS5",
    ]);
    assert_eq!(revised["record"]["id"], "mem-e2e-1");

    let list2 = env.run_json(&["memory", "list"]);
    let recs2 = list2["records"].as_array().expect("memory records array");
    assert_eq!(recs2.len(), 1);
    assert!(recs2[0]["content"].as_str().unwrap_or("").contains("FTS5"));

    let deleted = env.run_json(&["memory", "delete", "mem-e2e-1"]);
    assert_eq!(deleted["ok"], true);
    assert_eq!(deleted["deleted"], "mem-e2e-1");

    let list3 = env.run_json(&["memory", "list"]);
    assert_eq!(list3["records"].as_array().unwrap().len(), 0);

    // --- Streamlined CLI: Agent rooms, Scheduler list / tick, Plugin list ---
    let rooms = env.run_json(&["agent", "rooms", "--json"]);
    assert!(rooms["rooms"].is_array());

    let sched_list = env.run_json(&["scheduler", "list"]);
    assert!(sched_list.is_array());

    env.write_and_apply_mock_config(&mock.v1_endpoint());
    let tick_res = env.run_json(&["scheduler", "tick"]);
    assert_eq!(tick_res, json!([]));
}

// ============================================================================
// 3. Real Polyglot Workspace Indexing Verification (Rust + Swift + TypeScript)
// ============================================================================

#[test]
fn cli_wiki_indexes_rust_swift_and_typescript_repo_e2e() {
    let env = IsolatedEnv::new();
    let repo = env.workspace.join("sample_polyglot_repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::create_dir_all(repo.join("ios")).unwrap();
    fs::create_dir_all(repo.join("web")).unwrap();

    fs::write(
        repo.join("src/scoring.rs"),
        r#"pub struct ScoreCard {
    pub points: i32,
}

pub fn compute_score(base: i32) -> ScoreCard {
    ScoreCard { points: base * 2 }
}
"#,
    )
    .unwrap();

    fs::write(
        repo.join("src/engine.rs"),
        r#"use crate::scoring::{compute_score, ScoreCard};

pub fn run_scoring() -> ScoreCard {
    compute_score(21)
}
"#,
    )
    .unwrap();

    fs::write(
        repo.join("ios/ScoreView.swift"),
        "struct ScoreView { let points: Int }\n",
    )
    .unwrap();

    fs::write(
        repo.join("web/score.ts"),
        "export function formatScore(points: number): string { return `${points} pts`; }\n",
    )
    .unwrap();

    let store = nola_store::Store::open(&env.db_path).expect("open store");
    let stats = nola_modules::code_memory::index_workspace(&store, &repo, true)
        .expect("index polyglot repo");
    assert!(
        stats.files_indexed >= 4,
        "expected >=4 indexed polyglot files across Rust/Swift/TS, got {stats:?}"
    );
    assert!(
        stats.total_symbols >= 4,
        "expected >=4 indexed symbols across Rust/Swift/TS, got {stats:?}"
    );
}

// ============================================================================
// 4. CLI `nola run --json` SSE Tool Execution, Reasoning Effort, Profiles,
//    and `nola sessions` Lifecycle E2E
// ============================================================================

#[test]
fn cli_run_json_tools_reasoning_profiles_and_sessions_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());

    fs::write(
        env.workspace.join("notes.txt"),
        "alpha-beta-gamma-workspace-content\n",
    )
    .unwrap();

    // --- 4a. `nola run --json --reasoning-effort none --profile cautious` with read_file tool call ---
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "call_read_1".into(),
        name: "read_file".into(),
        arguments: json!({"path": "notes.txt"}),
    });
    mock.push_turn(MockSseTurn::Text {
        reasoning: None,
        text: "Read notes.txt successfully.".into(),
    });

    let run1_out = env.run_ok(&[
        "run",
        "--json",
        "--reasoning-effort",
        "none",
        "--profile",
        "cautious",
        "Read notes.txt and confirm",
    ]);
    let run1_events: Vec<Value> = run1_out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("bad NDJSON line `{l}`: {e}")))
        .collect();

    let sid1 = run1_events
        .iter()
        .find_map(|ev| ev.get("session_id").and_then(|v| v.as_str()))
        .expect("session_id in run1 events")
        .to_string();
    assert!(
        run1_events.iter().any(|ev| {
            ev["type"] == "tool_finished" && ev["name"] == "read_file" && ev["is_error"] == false
        }),
        "expected successful read_file tool_finished event: {run1_events:?}"
    );
    assert!(
        run1_events.iter().any(|ev| {
            ev["type"] == "text_delta"
                && ev["delta"]
                    .as_str()
                    .unwrap_or("")
                    .contains("Read notes.txt successfully.")
        }),
        "expected final text_delta event: {run1_events:?}"
    );

    let chat_reqs_1 = mock.chat_requests();
    assert_eq!(chat_reqs_1.len(), 2, "expected 2 LLM calls (tool + final)");
    assert_eq!(
        chat_reqs_1[0].body.as_ref().unwrap()["reasoning_effort"],
        "none"
    );
    let second_msgs = chat_reqs_1[1].body.as_ref().unwrap()["messages"]
        .as_array()
        .unwrap();
    assert!(
        second_msgs.iter().any(|m| {
            m["role"] == "tool"
                && m["content"]
                    .as_str()
                    .unwrap_or("")
                    .contains("alpha-beta-gamma-workspace-content")
        }),
        "tool result from read_file was not sent back to LLM: {second_msgs:?}"
    );

    // --- 4b. `--reasoning-effort high --profile cautious` blocks mutating `write_file` ---
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "call_write_blocked".into(),
        name: "write_file".into(),
        arguments: json!({"path": "blocked.txt", "content": "should not be written"}),
    });
    mock.push_turn(MockSseTurn::Text {
        reasoning: Some("Permission denied as expected in cautious mode.".into()),
        text: "Blocked under cautious profile.".into(),
    });

    std::fs::write(env.workspace.join("blocked.txt"), "keep-original").unwrap();
    let run2_out = env.run_ok(&[
        "run",
        "--json",
        "--reasoning-effort",
        "high",
        "--profile",
        "cautious",
        "Try overwriting blocked.txt",
    ]);
    let run2_events: Vec<Value> = run2_out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(
        std::fs::read_to_string(env.workspace.join("blocked.txt")).unwrap(),
        "keep-original",
        "cautious profile MUST NOT overwrite existing blocked.txt without approval!"
    );
    assert!(
        run2_events.iter().any(|ev| {
            ev["type"] == "tool_finished" && ev["name"] == "write_file" && ev["is_error"] == true
        }),
        "expected write_file denial under cautious profile: {run2_events:?}"
    );

    let chat_reqs_2 = mock.chat_requests();
    assert_eq!(chat_reqs_2.len(), 4);
    assert_eq!(
        chat_reqs_2[2].body.as_ref().unwrap()["reasoning_effort"],
        "high"
    );

    // --- 4c. `--reasoning-effort high --profile allow_all` allows `write_file` ---
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "call_write_allowed".into(),
        name: "write_file".into(),
        arguments: json!({"path": "allowed.txt", "content": "written-under-allow-all"}),
    });
    mock.push_turn(MockSseTurn::Text {
        reasoning: Some("Executed write under allow_all.".into()),
        text: "Wrote allowed.txt.".into(),
    });

    let run3_out = env.run_ok(&[
        "run",
        "--json",
        "--reasoning-effort",
        "high",
        "--profile",
        "allow_all",
        "Write allowed.txt",
    ]);
    let run3_events: Vec<Value> = run3_out
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(
        run3_events.iter().any(|ev| {
            ev["type"] == "tool_finished" && ev["name"] == "write_file" && ev["is_error"] == false
        }),
        "expected write_file to succeed under allow_all: {run3_events:?}"
    );
    assert_eq!(
        fs::read_to_string(env.workspace.join("allowed.txt")).unwrap(),
        "written-under-allow-all"
    );

    // --- 4d. Reject `--profile accept_edits` AND `--permission-profile accept_edits` ---
    let req_count_before_reject = mock.chat_requests().len();
    for flag in ["--profile", "--permission-profile"] {
        let out = env.run(&["run", "--json", flag, "accept_edits", "Should be rejected"]);
        assert!(
            !out.status.success(),
            "`nola run {flag} accept_edits` MUST fail with non-zero exit code!"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("accept_edits"),
            "expected error mentioning 'accept_edits' for `{flag}`, got: {stderr}"
        );
    }
    assert_eq!(
        mock.chat_requests().len(),
        req_count_before_reject,
        "rejected accept_edits runs must never reach the LLM endpoint"
    );

    // --- 4e. Sessions list, show, backup, delete ---
    let sessions_list = env.run_json(&["sessions", "list", "--json"]);
    let sess_arr = sessions_list["sessions"]
        .as_array()
        .expect("sessions array");
    assert!(
        sess_arr.len() >= 3,
        "expected at least 3 persisted sessions, got {sess_arr:?}"
    );
    assert!(sess_arr.iter().any(|s| s["id"] == sid1));

    let shown = env.run_json(&["sessions", "show", &sid1]);
    assert_eq!(shown["session"]["id"], sid1);
    assert!(shown["event_count"].as_u64().unwrap_or(0) > 0);
    assert!(!shown["messages"].as_array().unwrap().is_empty());

    mock.push_turn(MockSseTurn::Text {
        reasoning: None,
        text: "alpha-beta-gamma-workspace-content".into(),
    });
    env.run_ok(&[
        "run",
        "--json",
        "--no-tools",
        "--session",
        &sid1,
        "Repeat the file content from our conversation",
    ]);
    let resumed_requests = mock.chat_requests();
    let body = resumed_requests.last().unwrap().body.as_ref().unwrap();
    assert!(body["tools"].is_null());
    let resumed_messages = body["messages"].as_array().unwrap();
    assert!(resumed_messages
        .iter()
        .any(|message| message["role"] == "system"
            && message["content"]
                .as_str()
                .is_some_and(|text| text.contains("Tools are disabled"))));
    assert!(
        resumed_messages
            .iter()
            .any(|message| message["role"] == "assistant"
                && message["content"] == "Read notes.txt successfully."),
        "Explicit session ID must restore earlier turns"
    );
    let reopened = env.run_json(&["sessions", "show", &sid1]);
    assert_eq!(reopened["session"]["title"], shown["session"]["title"]);
    let roles: Vec<_> = reopened["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["role"].as_str().unwrap())
        .collect();
    assert_eq!(roles, ["user", "assistant", "user", "assistant"]);

    let backup_db = env.workspace.join("sessions-backup.db");
    let bkp = env.run_json(&["sessions", "backup", backup_db.to_str().unwrap()]);
    assert_eq!(bkp["backup"], backup_db.to_str().unwrap());
    assert!(backup_db.is_file(), "backup SQLite file must exist");

    // Verify backup DB is readable and retains `sid1`
    let bkp_show_out = env
        .cmd()
        .args([
            "--db",
            backup_db.to_str().unwrap(),
            "sessions",
            "show",
            &sid1,
        ])
        .output()
        .expect("run sessions show against backup");
    assert!(
        bkp_show_out.status.success(),
        "sessions show on backup DB failed: {}",
        String::from_utf8_lossy(&bkp_show_out.stderr)
    );
    let bkp_shown: Value = serde_json::from_slice(&bkp_show_out.stdout).unwrap();
    assert_eq!(bkp_shown["session"]["id"], sid1);

    // Delete `sid1` from primary DB and verify it is gone
    let del = env.run_json(&["sessions", "delete", &sid1]);
    assert_eq!(del["ok"], true);
    assert_eq!(del["deleted"], true);

    let after_del = env.run_json(&["sessions", "list", "--json"]);
    assert!(
        !after_del["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s["id"] == sid1),
        "deleted session {sid1} still appears in `nola sessions list`"
    );
    let show_deleted = env.run(&["sessions", "show", &sid1]);
    assert!(
        !show_deleted.status.success(),
        "showing deleted session must fail"
    );
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "limited_read".into(),
        name: "read_file".into(),
        arguments: json!({"path": "notes.txt"}),
    });
    let limited = env.run(&["run", "--json", "--max-steps", "1", "Read notes.txt"]);
    assert!(!limited.status.success());
    let last: Value = serde_json::from_slice(
        limited
            .stdout
            .trim_ascii_end()
            .rsplit(|b| *b == b'\n')
            .next()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(last["stop_reason"], "max_steps");

    for index in 0..7 {
        mock.push_turn(MockSseTurn::ToolCall {
            call_id: format!("repeated_read_{index}"),
            name: "read_file".into(),
            arguments: json!({"path": "notes.txt"}),
        });
    }
    let stalled = env.run(&["run", "--json", "--lang", "zh-Hans", "Read notes again"]);
    assert!(!stalled.status.success());
    let last = String::from_utf8(stalled.stdout).unwrap();
    let terminal: Value = serde_json::from_str(last.lines().last().unwrap()).unwrap();
    assert_eq!(terminal["stop_reason"], "no_progress");
    assert!(String::from_utf8_lossy(&stalled.stderr).contains("无进展"));
}

// ============================================================================
// 5. Real Interactive PTY TUI E2E Test (`openpty` + `nola tui`)
// ============================================================================

#[cfg(unix)]
fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b {
            if i + 1 < bytes.len() && bytes[i + 1] == b'[' {
                i += 2;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            } else if i + 1 < bytes.len() && bytes[i + 1] == b']' {
                i += 2;
                while i < bytes.len() && bytes[i] != 0x07 {
                    if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
                continue;
            } else {
                i += 2;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TermColor {
    Default,
    Ansi16(u8),
    Palette256(u8),
}

#[cfg(unix)]
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
struct TermCell {
    ch: char,
    fg: TermColor,
    bg: TermColor,
    bold: bool,
    dim: bool,
    continuation: bool,
}

#[cfg(unix)]
impl Default for TermCell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: TermColor::Default,
            bg: TermColor::Default,
            bold: false,
            dim: false,
            continuation: false,
        }
    }
}

#[cfg(unix)]
fn vt_char_width(c: char) -> usize {
    if c.is_control() {
        return 0;
    }
    let cp = c as u32;
    if (0x0300..=0x036F).contains(&cp)
        || (0x1AB0..=0x1AFF).contains(&cp)
        || (0x1DC0..=0x1DFF).contains(&cp)
        || (0x200B..=0x200F).contains(&cp)
        || cp == 0x2060
        || (0x20D0..=0x20FF).contains(&cp)
        || (0xFE00..=0xFE0F).contains(&cp)
        || (0xFE20..=0xFE2F).contains(&cp)
        || cp == 0xFEFF
        || (0xE0100..=0xE01EF).contains(&cp)
    {
        return 0;
    }
    if (0x1100..=0x115F).contains(&cp)
        || (0x231A..=0x231B).contains(&cp)
        || (0x23E9..=0x23F3).contains(&cp)
        || (0x23F8..=0x23FA).contains(&cp)
        || (0x2600..=0x26FF).contains(&cp)
        || (0x2700..=0x27BF).contains(&cp)
        || (0x2E80..=0xA4CF).contains(&cp)
        || (0xAC00..=0xD7A3).contains(&cp)
        || (0xF900..=0xFAFF).contains(&cp)
        || (0xFE10..=0xFE6F).contains(&cp)
        || (0xFF00..=0xFF60).contains(&cp)
        || (0xFFE0..=0xFFE6).contains(&cp)
        || (0x1F300..=0x1FAFF).contains(&cp)
        || (0x20000..=0x2FFFD).contains(&cp)
    {
        2
    } else {
        1
    }
}

/// Stateful 2D VT100/ANSI terminal emulator that verifies actual rendered cell geometry,
/// box-border closure & right-edge alignment, background tints, and colors — not just flat text.
#[cfg(unix)]
struct VirtualTerminal {
    cols: usize,
    rows: usize,
    grid: Vec<Vec<TermCell>>,
    cx: usize,
    cy: usize,
    fg: TermColor,
    bg: TermColor,
    bold: bool,
    dim: bool,
    pending_utf8: Vec<u8>,
    pending_esc: String,
    updating_frame: bool,
}

#[cfg(unix)]
impl VirtualTerminal {
    fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            grid: vec![vec![TermCell::default(); cols]; rows],
            cx: 0,
            cy: 0,
            fg: TermColor::Default,
            bg: TermColor::Default,
            bold: false,
            dim: false,
            pending_utf8: Vec::new(),
            pending_esc: String::new(),
            updating_frame: false,
        }
    }

    fn reset(&mut self) {
        self.grid = vec![vec![TermCell::default(); self.cols]; self.rows];
        self.cx = 0;
        self.cy = 0;
        self.fg = TermColor::Default;
        self.bg = TermColor::Default;
        self.bold = false;
        self.dim = false;
    }

    fn feed_bytes(&mut self, bytes: &[u8]) {
        self.pending_utf8.extend_from_slice(bytes);
        let mut valid_len = self.pending_utf8.len();
        while valid_len > 0 {
            match std::str::from_utf8(&self.pending_utf8[..valid_len]) {
                Ok(s) => {
                    let owned = s.to_string();
                    self.pending_utf8.drain(..valid_len);
                    self.feed_str(&owned);
                    return;
                }
                Err(e) => {
                    let up_to = e.valid_up_to();
                    if up_to > 0 {
                        let owned = std::str::from_utf8(&self.pending_utf8[..up_to])
                            .unwrap()
                            .to_string();
                        self.pending_utf8.drain(..up_to);
                        self.feed_str(&owned);
                        return;
                    }
                    if e.error_len().is_none() {
                        // Incomplete trailing UTF-8 sequence — wait for next read.
                        return;
                    }
                    // Skip invalid byte
                    self.pending_utf8.remove(0);
                    valid_len = self.pending_utf8.len();
                }
            }
        }
    }

    fn feed_str(&mut self, input: &str) {
        let data = if self.pending_esc.is_empty() {
            input.to_string()
        } else {
            let mut s = std::mem::take(&mut self.pending_esc);
            s.push_str(input);
            s
        };
        let chars: Vec<char> = data.chars().collect();
        let mut i = 0usize;
        while i < chars.len() {
            let ch = chars[i];
            if ch == '\x1b' {
                if i + 1 >= chars.len() {
                    self.pending_esc = chars[i..].iter().collect();
                    return;
                }
                if chars[i + 1] == '[' {
                    let mut j = i + 2;
                    while j < chars.len() && !('@'..='~').contains(&chars[j]) {
                        j += 1;
                    }
                    if j >= chars.len() {
                        self.pending_esc = chars[i..].iter().collect();
                        return;
                    }
                    let seq: String = chars[i + 2..j].iter().collect();
                    let final_ch = chars[j];
                    self.handle_csi(&seq, final_ch);
                    i = j + 1;
                    continue;
                }
                // Questions to the terminal, such as its colors, print nothing.
                if chars[i + 1] == ']' {
                    let Some(end) = (i + 2..chars.len()).find(|&j| chars[j] == '\x07' || (chars[j] == '\\' && chars[j - 1] == '\x1b')) else {
                        self.pending_esc = chars[i..].iter().collect();
                        return;
                    };
                    i = end + 1;
                    continue;
                }
                i += 2;
                continue;
            }
            match ch {
                '\r' => self.cx = 0,
                '\n' if self.cy + 1 == self.rows => {
                    self.grid.remove(0);
                    self.grid.push(vec![TermCell::default(); self.cols]);
                }
                '\n' => self.cy += 1,
                c if !c.is_control() => {
                    let w = vt_char_width(c);
                    if w > 0 && self.cy < self.rows && self.cx < self.cols {
                        self.grid[self.cy][self.cx] = TermCell {
                            ch: c,
                            fg: self.fg,
                            bg: self.bg,
                            bold: self.bold,
                            dim: self.dim,
                            continuation: false,
                        };
                        if w == 2 && self.cx + 1 < self.cols {
                            self.grid[self.cy][self.cx + 1] = TermCell {
                                ch: '\0',
                                fg: self.fg,
                                bg: self.bg,
                                bold: self.bold,
                                dim: self.dim,
                                continuation: true,
                            };
                        }
                        self.cx = (self.cx + w).min(self.cols);
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }

    fn handle_csi(&mut self, seq: &str, final_ch: char) {
        if seq == "?2026" {
            self.updating_frame = final_ch == 'h';
        }
        if seq.starts_with('?') {
            return;
        }
        let parts: Vec<usize> = if seq.is_empty() {
            Vec::new()
        } else {
            seq.split(';')
                .map(|p| p.parse::<usize>().unwrap_or(0))
                .collect()
        };
        match final_ch {
            'H' | 'f' => {
                let row = parts.first().copied().unwrap_or(1).saturating_sub(1);
                let col = parts.get(1).copied().unwrap_or(1).saturating_sub(1);
                self.cy = row.min(self.rows.saturating_sub(1));
                self.cx = col.min(self.cols.saturating_sub(1));
            }
            'K' => {
                let mode = parts.first().copied().unwrap_or(0);
                let range = match mode {
                    0 => self.cx..self.cols,
                    1 => 0..(self.cx.saturating_add(1).min(self.cols)),
                    _ => 0..self.cols,
                };
                for x in range {
                    if x < self.cols {
                        self.grid[self.cy][x] = TermCell::default();
                    }
                }
            }
            'A' => self.cy = self.cy.saturating_sub(parts.first().copied().unwrap_or(1).max(1)),
            'J' if parts.first().copied().unwrap_or(0) == 0 => {
                for x in self.cx..self.cols { self.grid[self.cy][x] = TermCell::default(); }
                for row in self.cy + 1..self.rows { self.grid[row] = vec![TermCell::default(); self.cols]; }
            }
            'J' => self.reset(),
            'm' => {
                let codes = if parts.is_empty() { vec![0] } else { parts };
                let mut k = 0;
                while k < codes.len() {
                    match codes[k] {
                        0 => {
                            self.fg = TermColor::Default;
                            self.bg = TermColor::Default;
                            self.bold = false;
                            self.dim = false;
                        }
                        1 => self.bold = true,
                        2 => self.dim = true,
                        22 => {
                            self.bold = false;
                            self.dim = false;
                        }
                        p @ 30..=37 => self.fg = TermColor::Ansi16((p - 30) as u8),
                        39 => self.fg = TermColor::Default,
                        p @ 40..=47 => self.bg = TermColor::Ansi16((p - 40) as u8),
                        49 => self.bg = TermColor::Default,
                        p @ 90..=97 => self.fg = TermColor::Ansi16((p - 90 + 8) as u8),
                        38 if k + 2 < codes.len() && codes[k + 1] == 5 => {
                            self.fg = TermColor::Palette256(codes[k + 2] as u8);
                            k += 2;
                        }
                        48 if k + 2 < codes.len() && codes[k + 1] == 5 => {
                            self.bg = TermColor::Palette256(codes[k + 2] as u8);
                            k += 2;
                        }
                        _ => {}
                    }
                    k += 1;
                }
            }
            _ => {}
        }
    }

    fn row_text(&self, row: usize) -> String {
        let mut s = String::new();
        for cell in &self.grid[row] {
            if !cell.continuation {
                s.push(cell.ch);
            }
        }
        s.trim_end().to_string()
    }

    fn screen_text(&self) -> String {
        (0..self.rows)
            .map(|r| self.row_text(r))
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Enforces that EVERY rounded box on the 2D screen is completely enclosed on all 4 sides
    /// with exact left/right column alignment and zero legacy half-open `┌`/`└` borders.
    fn assert_all_boxes_closed_and_aligned(&self) {
        self.assert_boxes_from_row(0);
    }

    fn assert_boxes_from_row(&self, start: usize) {
        let dump = self.screen_text();
        let mut active_box: Option<(usize, usize, usize)> = None; // (start_row, left_col, right_col)
        let mut boxes_found = 0usize;

        for r in start..self.rows {
            let row = &self.grid[r];
            for c in 0..self.cols {
                assert!(
                    row[c].ch != '┌' && row[c].ch != '└',
                    "Found legacy half-open border '{}' at ({r},{c})!\nScreen:\n{dump}",
                    row[c].ch
                );
            }
            let top_left = row.iter().position(|cell| cell.ch == '╭');
            let top_right = row.iter().rposition(|cell| cell.ch == '╮');
            let bot_left = row.iter().position(|cell| cell.ch == '╰');
            let bot_right = row.iter().rposition(|cell| cell.ch == '╯');

            if let Some(lc) = top_left {
                let rc = top_right.unwrap_or_else(|| {
                    panic!("Unclosed top border `╭` without `╮` at row {r}!\nScreen:\n{dump}")
                });
                assert!(
                    rc > lc + 4,
                    "Degenerate box width at row {r}: lc={lc}, rc={rc}\nScreen:\n{dump}"
                );
                assert!(
                    active_box.is_none(),
                    "Nested or unclosed previous box before row {r}\nScreen:\n{dump}"
                );
                active_box = Some((r, lc, rc));
                boxes_found += 1;
            } else if let Some(lc) = bot_left {
                let rc = bot_right.unwrap_or_else(|| {
                    panic!("Unclosed bottom border `╰` without `╯` at row {r}!\nScreen:\n{dump}")
                });
                let (sr, exp_lc, exp_rc) = active_box.take().unwrap_or_else(|| {
                    panic!("Orphan bottom border `╰...╯` at row {r}\nScreen:\n{dump}")
                });
                assert_eq!(
                    (lc, rc),
                    (exp_lc, exp_rc),
                    "Box bottom corners ({lc},{rc}) at row {r} misaligned with top ({exp_lc},{exp_rc}) from row {sr}!\nScreen:\n{dump}"
                );
            } else if let Some((sr, exp_lc, exp_rc)) = active_box {
                // A table has rules between its rows.
                let side = |ch: char, rule: char| if ch == rule { '│' } else { ch };
                assert_eq!(
                    side(row[exp_lc].ch, '├'), '│',
                    "Box left border missing/misaligned at row {r} col {exp_lc} (box started at row {sr})\nScreen:\n{dump}"
                );
                assert_eq!(
                    side(row[exp_rc].ch, '┤'), '│',
                    "Box right border missing/misaligned at row {r} col {exp_rc} (box started at row {sr}, got '{}')\nScreen:\n{dump}",
                    row[exp_rc].ch
                );
            }
        }
        assert!(
            active_box.is_none(),
            "Box opened at {:?} was never closed with `╰...╯`!\nScreen:\n{dump}",
            active_box
        );
        assert!(
            boxes_found > 0,
            "Expected at least one full-enclosed rounded box on screen!\nScreen:\n{dump}"
        );
    }

    /// Verifies minimalist top chrome (no harsh DarkBlue banner) and clean bottom status bar.
    fn assert_minimalist_chrome(&self) {
        let dump = self.screen_text();
        for c in 0..self.cols {
            assert_ne!(
                self.grid[0][c].bg,
                TermColor::Ansi16(4),
                "Row 0 must not use harsh solid DarkBlue banner!\nScreen:\n{dump}"
            );
        }
        let row0 = self.row_text(0);
        assert!(
            row0.contains("nola"),
            "Top bar should display `Nola`, got: `{row0}`\nScreen:\n{dump}"
        );
        let last_row = self.row_text(self.rows - 1);
        assert!(
            last_row.contains("ctx") || last_row.contains("上下文"),
            "Bottom status bar should display Context %, got: `{last_row}`\nScreen:\n{dump}"
        );
    }

    /// Verifies user message has NO `You` label and uses full-width subtle background tint + `▎`.
    fn assert_user_message_tinted_without_you(&self, snippet: &str) {
        let dump = self.screen_text();
        assert!(
            !dump.contains("▸ You") && !dump.contains("You\n"),
            "User message must NOT render redundant `You` header!\nScreen:\n{dump}"
        );
        let row_idx = (2..self.rows)
            .find(|&r| self.row_text(r).contains(snippet))
            .unwrap_or_else(|| {
                panic!("Could not find user message `{snippet}` on 2D screen!\nScreen:\n{dump}")
            });
        let row = &self.grid[row_idx];
        assert!(
            row.iter().any(|c| c.ch == '▎'),
            "User message row {row_idx} should have left accent `▎`\nScreen:\n{dump}"
        );
        let tinted_cells = row.iter().filter(|c| c.bg != TermColor::Default).count();
        assert!(
            tinted_cells >= self.cols.saturating_sub(6),
            "User message row {row_idx} should be full-width background tinted (got {tinted_cells}/{} tinted cells)\nScreen:\n{dump}",
            self.cols
        );
    }

    fn assert_row_has_red_fg(&self, snippet: &str) {
        let dump = self.screen_text();
        let row_idx = (2..self.rows)
            .find(|&r| self.row_text(r).contains(snippet))
            .unwrap_or_else(|| {
                panic!("Could not find error row `{snippet}` on 2D screen!\nScreen:\n{dump}")
            });
        let has_red = self.grid[row_idx].iter().any(|c| {
            matches!(
                c.fg,
                TermColor::Ansi16(1) | TermColor::Ansi16(9) | TermColor::Palette256(203)
            )
        });
        assert!(
            has_red,
            "Expected red foreground on error row {row_idx} (`{snippet}`)\nScreen:\n{dump}"
        );
    }
}

#[cfg(unix)]
struct PtySession {
    master_fd: libc::c_int,
    child: std::process::Child,
    raw_log: Vec<u8>,
    clean_log: String,
    vt: VirtualTerminal,
}

#[cfg(unix)]
impl PtySession {
    fn spawn(env: &IsolatedEnv) -> Self {
        Self::spawn_with_opts(env, &env.workspace, "en_US.UTF-8", 132, 36)
    }

    fn spawn_with_opts(
        env: &IsolatedEnv,
        project_dir: &std::path::Path,
        lang: &str,
        cols: u16,
        rows: u16,
    ) -> Self {
        Self::spawn_command(env, project_dir, lang, cols, rows, &["tui"])
    }

    fn spawn_command(
        env: &IsolatedEnv,
        project_dir: &std::path::Path,
        lang: &str,
        cols: u16,
        rows: u16,
        args: &[&str],
    ) -> Self {
        use std::os::unix::process::CommandExt;

        let mut master: libc::c_int = -1;
        let mut slave: libc::c_int = -1;
        let mut ws = libc::winsize {
            ws_row: rows,
            ws_col: cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let rc = unsafe {
            libc::openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut ws,
            )
        };
        assert_eq!(rc, 0, "openpty failed: {}", std::io::Error::last_os_error());

        // Set master non-blocking so reads never hang
        unsafe {
            let flags = libc::fcntl(master, libc::F_GETFL);
            libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);
            libc::fcntl(master, libc::F_SETFD, libc::FD_CLOEXEC);
        }

        let mut cmd = env.cmd();
        cmd.env("TERM", "xterm-256color")
            .env("NOLA_LANG", lang)
            .args(args)
            .arg("--db")
            .arg(&env.db_path)
            .arg("--project")
            .arg(project_dir);

        unsafe {
            cmd.pre_exec(move || {
                if libc::setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "ios"))]
                {
                    let _ = libc::ioctl(slave, libc::TIOCSCTTY as libc::c_ulong, 0);
                }
                #[cfg(target_os = "linux")]
                {
                    let _ = libc::ioctl(slave, libc::TIOCSCTTY as libc::c_ulong, 0);
                }
                if libc::dup2(slave, 0) < 0 || libc::dup2(slave, 1) < 0 || libc::dup2(slave, 2) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                if slave > 2 {
                    libc::close(slave);
                }
                libc::close(master);
                Ok(())
            });
        }

        let child = cmd.spawn().expect("spawn nola tui inside PTY");
        unsafe {
            libc::close(slave);
        }

        Self {
            master_fd: master,
            child,
            raw_log: Vec::new(),
            clean_log: String::new(),
            vt: VirtualTerminal::new(cols as usize, rows as usize),
        }
    }

    fn drain_once(&mut self) -> usize {
        let mut buf = [0u8; 8192];
        let mut total = 0;
        loop {
            let n = unsafe { libc::read(self.master_fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n > 0 {
                let slice = &buf[..n as usize];
                self.vt.feed_bytes(slice);
                self.raw_log.extend_from_slice(slice);
                total += n as usize;
            } else {
                break;
            }
        }
        if total > 0 {
            // A PTY read can stop in the middle of a CJK character.
            let complete = match std::str::from_utf8(&self.raw_log) {
                Err(e) if e.error_len().is_none() => &self.raw_log[..e.valid_up_to()],
                _ => self.raw_log.as_slice(),
            };
            self.clean_log = strip_ansi(&String::from_utf8_lossy(complete));
        }
        total
    }

    fn wait_screen_contains(&mut self, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            self.drain_once();
            if !self.vt.updating_frame && self.vt.screen_text().contains(needle) {
                return;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                self.drain_once();
                panic!(
                    "nola tui exited early ({status:?}) while waiting for `{needle}` on 2D screen.\n2D Screen:\n{}",
                    self.vt.screen_text()
                );
            }
            if Instant::now() >= deadline {
                panic!(
                    "timed out waiting for `{needle}` on live 2D screen.\n2D Screen:\n{}",
                    self.vt.screen_text()
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_screen_missing(&mut self, needle: &str, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            self.drain_once();
            if !self.vt.updating_frame && !self.vt.screen_text().contains(needle) {
                return;
            }
            if Instant::now() >= deadline {
                panic!(
                    "timed out waiting for `{needle}` to disappear from live 2D screen.\n2D Screen:\n{}",
                    self.vt.screen_text()
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn wait_for(&mut self, needle: &str, since_offset: usize, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        loop {
            self.drain_once();
            if self.clean_log.len() >= since_offset
                && self.clean_log[since_offset..].contains(needle)
            {
                return;
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                self.drain_once();
                panic!(
                    "nola tui exited early ({status:?}) while waiting for `{needle}`.\nCaptured screen output:\n{}",
                    &self.clean_log[since_offset.min(self.clean_log.len())..]
                );
            }
            if Instant::now() >= deadline {
                panic!(
                    "timed out waiting for `{needle}` in PTY output.\nCaptured tail:\n{}",
                    &self.clean_log[since_offset.min(self.clean_log.len())..]
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }

    fn send_raw(&mut self, payload: &[u8]) -> usize {
        self.drain_once();
        let mark = self.clean_log.len();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut written = 0;
        while written < payload.len() {
            let n = unsafe {
                libc::write(
                    self.master_fd,
                    payload[written..].as_ptr().cast(),
                    payload.len() - written,
                )
            };
            if n > 0 {
                written += n as usize;
            } else {
                assert!(Instant::now() < deadline, "timed out writing PTY input");
                thread::sleep(Duration::from_millis(10));
            }
        }
        mark
    }

    fn send_command(&mut self, line: &str) -> usize {
        let payload = format!("{line}\r");
        self.send_raw(payload.as_bytes())
    }

    fn wait_exit(mut self, timeout: Duration) -> (std::process::ExitStatus, String) {
        let deadline = Instant::now() + timeout;
        loop {
            self.drain_once();
            if let Ok(Some(status)) = self.child.try_wait() {
                self.drain_once();
                let clean = self.clean_log.clone();
                return (status, clean);
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                let _ = self.child.wait();
                panic!(
                    "timed out waiting for `nola tui` to exit cleanly.\nCaptured PTY output:\n{}",
                    self.clean_log
                );
            }
            thread::sleep(Duration::from_millis(25));
        }
    }
}

#[cfg(unix)]
impl Drop for PtySession {
    fn drop(&mut self) {
        unsafe {
            libc::close(self.master_fd);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
#[test]
fn tui_real_pty_interactive_slash_commands_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();

    // Seed isolated temp DB & workspace so TUI has model, memory, skill, and checkpointable file
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    env.run_json(&[
        "memory",
        "create",
        "--title",
        "PTY Memory Fact",
        "--content",
        "Remember isolated PTY testing",
    ]);
    let skill_dir = env.workspace.join(".nola/skills/pty-demo-skill");
    fs::create_dir_all(&skill_dir).unwrap();
    fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: pty-demo-skill\ndescription: Demo skill for PTY TUI verification\n---\nHello.\n",
    )
    .unwrap();
    fs::write(
        env.workspace.join("tracked.txt"),
        "initial checkpoint content\n",
    )
    .unwrap();

    let mut pty = PtySession::spawn(&env);
    let t = Duration::from_secs(8);

    // 1. TUI boots cleanly into minimalist welcome screen with `›` prompt
    pty.wait_for("nola", 0, t);
    pty.wait_for("›", 0, t);

    // 1b. Typing `/co` opens live floating full-enclosed slash command menu;
    // first Esc dismisses menu, second Esc clears composer back to placeholder.
    let m = pty.send_raw(b"/co");
    pty.wait_for("╭─", m, t);
    pty.wait_for("╮", m, t);
    pty.wait_for("/compact", m, t);
    pty.wait_for("╰─", m, t);
    pty.wait_for("╯", m, t);
    let _ = pty.send_raw(b"\x1b");
    thread::sleep(Duration::from_millis(300));
    let m = pty.send_raw(b"\x03");
    pty.wait_for("Ask anything…", m, t);

    // 2. `/help`
    let m = pty.send_command("/help");
    pty.wait_for("Commands (1/", m, t);
    pty.wait_for("Type to filter", m, t);
    let m = pty.send_raw(b"worktree");
    pty.wait_for("Commands (1/", m, t);
    let _ = pty.send_raw(b"\x1b");
    thread::sleep(Duration::from_millis(300));

    // 3. `/status`
    let m = pty.send_command("/status");
    pty.wait_for("Permission mode  Workspace Auto", m, t);

    let m = pty.send_command("/diff");
    pty.wait_for("not a Git repository", m, t);

    // 4. `/permissions` under both of its names, and a mode that does not exist
    let m = pty.send_command("/permissions cautious");
    pty.wait_for("Permission mode is now 'Cautious'", m, t);

    let m = pty.send_command("/allow workspace_auto");
    pty.wait_for("Permission mode is now 'Workspace Auto'", m, t);

    let m = pty.send_command("/allow allow_all");
    pty.wait_for("Permission mode is now 'Allow all'", m, t);

    let m = pty.send_command("/allow accept_edits");
    pty.wait_for("workspace_auto · cautious · allow_all", m, t);

    // Confirm permission stayed `allow_all` after rejected `/allow accept_edits`
    let m = pty.send_command("/status");
    pty.wait_for("Permission mode  Allow all", m, t);

    // 5. `/thinking high` & `/thinking none`
    let m = pty.send_command("/thinking high");
    pty.wait_for("Switched reasoning effort to 'high'", m, t);

    let m = pty.send_command("/thinking none");
    pty.wait_for("Switched reasoning effort to 'none'", m, t);

    // Levels that only some models have work here as in the apps.
    let m = pty.send_command("/thinking xhigh");
    pty.wait_for("Switched reasoning effort to 'extra high'", m, t);

    // 5b. Interactive `/model` picker modal: full-enclosed box -> Enter confirms active model
    let m = pty.send_command("/model");
    pty.wait_for("╭─", m, t);
    pty.wait_for("Select Model", m, t);
    pty.wait_for("╮", m, t);
    pty.wait_for("filter›", m, t);
    let m = pty.send_raw(b"\r");
    pty.wait_for("Switched active model to", m, t);
    pty.wait_for("Reasoning Effort ·", m, t);
    pty.send_raw(b"\x1b");
    pty.wait_screen_contains("Ask anything…", t);

    // 5c. Interactive `/thinking` picker modal: open -> Esc cancels back to composer
    let m = pty.send_command("/thinking");
    pty.wait_for("Select Reasoning Effort", m, t);
    let m = pty.send_raw(b"\x1b");
    pty.wait_for("›", m, t);

    // 6. `/plan on` & `/plan off`
    let m = pty.send_command("/plan on");
    pty.wait_for("Plan Mode enabled [PLAN]", m, t);

    let m = pty.send_command("/plan off");
    pty.wait_for("Plan Mode disabled.", m, t);

    // 7. `/memory list`
    let m = pty.send_command("/memory list");
    pty.wait_for("PTY Memory Fact", m, t);

    // 8. `/skills`
    let m = pty.send_command("/skills");
    pty.wait_for("pty-demo-skill", m, t);

    // 9. `/tools` lists tools, and `/tools <words>` those that match
    let m = pty.send_command("/tools");
    pty.wait_for("• ", m, t);
    let m = pty.send_command("/tools read_file");
    pty.wait_for("• read_file — ", m, t);

    // 10. One command saves a checkpoint and lists them, also under its old name
    let m = pty.send_command("/checkpoint pty-snap");
    pty.wait_for("Created checkpoint", m, t);
    let m = pty.send_command("/checkpoints");
    pty.wait_for("• pty-snap", m, t);

    // An old name leads to the command that took its place.
    let m = pty.send_raw(b"/cle");
    pty.wait_for("/new", m, t);
    let _ = pty.send_raw(b"\x1b");
    thread::sleep(Duration::from_millis(300));
    let m = pty.send_raw(b"\x03");
    pty.wait_for("Ask anything…", m, t);
    let m = pty.send_command("/config");
    pty.wait_for("Database         ", m, t);

    for args in [&["init", "-q"][..], &["add", "tracked.txt"]] {
        let status = Command::new("git")
            .args(args)
            .current_dir(&env.workspace)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    }
    let m = pty.send_command("/diff");
    pty.wait_for("A  tracked.txt", m, t);
    let m = pty.send_command("/diff --staged");
    pty.wait_for("1 insertion", m, t);

    // 11. `/quit` exits cleanly with code 0 and zero panic
    let _ = pty.send_command("/quit");
    let (status, full_screen) = pty.wait_exit(Duration::from_secs(8));
    assert!(
        status.success(),
        "expected `nola tui` to exit with code 0 after /quit, got {status:?}\nscreen:\n{full_screen}"
    );
    assert!(
        !full_screen.contains("panicked at"),
        "detected panic in TUI output:\n{full_screen}"
    );
    assert!(!full_screen.contains("git diff --no-index"));
}

// ============================================================================
// 6. 2D Terminal UI Geometry, CJK Alignment, Git Subdir & Picker Persistence E2E
// ============================================================================

#[cfg(unix)]
#[test]
fn tui_pty_2d_cjk_git_subdir_slash_menu_and_model_picker_persistence_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();

    // Multi-model config so /model picker has multiple entries to filter & switch
    let cfg_path = env.workspace.join("nola.json");
    fs::write(
        &cfg_path,
        serde_json::to_string_pretty(&json!({
            "llm": {
                "default_model": { "connection": "primary", "model": "mock-reasoner-7b" },
                "connections": [
                    {
                        "id": "primary",
                        "endpoint": mock.v1_endpoint(),
                        "protocol": "chat_completions",
                        "api_key": "sk-mock-primary",
                        "models": [
                            { "id": "mock-reasoner-7b", "context_window": 131072 },
                            { "id": "mock-coder-14b", "context_window": 262144 }
                        ]
                    },
                    {
                        "id": "backup",
                        "endpoint": mock.v1_endpoint(),
                        "protocol": "chat_completions",
                        "api_key": "sk-mock-backup",
                        "models": [
                            { "id": "openrouter/free", "context_window": 128000 }
                        ]
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();
    env.run_json(&["config", "apply", cfg_path.to_str().unwrap()]);

    // Create a Git repo at workspace root and launch TUI inside `scripts/` subdirectory!
    assert!(Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .current_dir(&env.workspace)
        .status()
        .unwrap()
        .success());
    let subdir = env.workspace.join("scripts");
    fs::create_dir_all(&subdir).unwrap();

    let t = Duration::from_secs(8);
    let mut pty = PtySession::spawn_with_opts(&env, &subdir, "zh-Hans", 104, 30);

    // 1. Verify minimalist zh-Hans welcome chrome & Git subdirectory root warning on 2D screen
    pty.wait_screen_contains("scripts · main", t);
    pty.wait_screen_contains("仓库根", t);
    pty.vt.assert_minimalist_chrome();

    // 2. Typing `/co` opens floating live slash menu -> verify ALL 4 box borders & CJK column alignment!
    let _ = pty.send_raw(b"/co");
    pty.wait_screen_contains("/compact", t);
    pty.wait_screen_contains("压缩模型上下文", t);
    pty.vt.assert_all_boxes_closed_and_aligned();

    // Esc dismisses slash menu cleanly, Ctrl+C clears `/co` back to placeholder
    let _ = pty.send_raw(b"\x1b");
    pty.wait_screen_missing("压缩模型上下文", t);
    let _ = pty.send_raw(b"\x03");
    pty.wait_screen_contains("输入消息…", t);

    // 3. `/model` opens interactive picker -> verify 4-sided full box -> filter `coder` -> Enter switches!
    let _ = pty.send_command("/model");
    pty.wait_screen_contains("选择模型", t);
    pty.wait_screen_contains("筛选›", t);
    pty.vt.assert_all_boxes_closed_and_aligned();

    let _ = pty.send_raw(b"coder");
    pty.wait_screen_contains("(1/1)", t);
    pty.wait_screen_contains("mock-coder-14b", t);
    pty.vt.assert_all_boxes_closed_and_aligned();

    let _ = pty.send_raw(b"\r");
    pty.wait_screen_contains("已切换当前模型为 primary:mock-coder-14b", t);
    pty.wait_screen_contains("mock-coder-14b · 工作区自主", t);
    pty.wait_screen_contains("选择思考强度", t);
    pty.send_raw(b"\x1b");
    pty.wait_screen_missing("选择思考强度", t);

    // 4. `/allow` opens interactive permission picker -> verify full box -> move to 全部允许
    let _ = pty.send_command("/allow");
    pty.wait_screen_contains("权限模式 (2/3)", t);
    pty.vt.assert_all_boxes_closed_and_aligned();
    let _ = pty.send_raw(b"\x1b[B");
    pty.wait_screen_contains("不再询问，直接执行，包括删除和敏感文件", t);
    pty.vt.assert_all_boxes_closed_and_aligned();
    thread::sleep(Duration::from_millis(80));
    let _ = pty.send_raw(b"\r");
    pty.wait_screen_contains("已切换权限模式为「全部允许」", t);
    pty.wait_screen_contains("全部允许", t);

    // 5. `/model` belongs to this conversation. Resuming it keeps the choice, and a new
    // conversation still starts with the default model of the host.
    mock.push_turn(MockSseTurn::Text { reasoning: None, text: "已用所选模型回答。".into() });
    let _ = pty.send_command("用所选模型回答");
    pty.wait_screen_contains("已用所选模型回答。", t);
    let _ = pty.send_command("/quit");
    let (status, _) = pty.wait_exit(t);
    assert!(status.success());

    for (args, model) in [(&["tui", "--resume"][..], "mock-coder-14b · "), (&["tui"][..], "mock-reasoner-7b · ")] {
        let mut again = PtySession::spawn_command(&env, &subdir, "zh-Hans", 104, 30, args);
        again.wait_screen_contains(model, t);
        again.wait_screen_contains("上下文", t);
        again.vt.assert_minimalist_chrome();
        let _ = again.send_command("/quit");
        assert!(again.wait_exit(t).0.success());
    }

    // Bots stand in the same list. One answers in a chat and a folder of its own, and leaving it leads back here.
    for (id, name, shown) in [("helper", "研究助理", true), ("hidden", "不出现的助理", false)] {
        let bot = serde_json::from_value(json!({"id": id, "name": name, "description": "查资料", "workspace_path": "", "show_in_composer": shown})).unwrap();
        nola_modules::bots::upsert_bot_from_snapshot(&nola_store::Store::open(&env.db_path).unwrap(), &env.home.join(".nola/bots"), bot, None).unwrap();
    }
    let mut bots = PtySession::spawn_with_opts(&env, &subdir, "zh-Hans", 104, 30);
    bots.wait_screen_contains("输入消息…", t);
    bots.send_command("/model");
    bots.wait_screen_contains("Bot · 新会话 · 查资料", t);
    bots.wait_screen_missing("不出现的助理", t);
    bots.send_raw("研究".as_bytes());
    bots.wait_screen_contains("(1/1)", t);
    bots.vt.assert_all_boxes_closed_and_aligned();
    bots.send_raw(b"\r");
    bots.wait_screen_contains("Bot · 研究助理 · 新会话", t);
    bots.wait_screen_missing("scripts · main", t);
    mock.push_turn(MockSseTurn::Text { reasoning: None, text: "我是研究助理。".into() });
    bots.send_command("你是谁");
    bots.wait_screen_contains("我是研究助理。", t);
    bots.send_command("/model");
    bots.wait_screen_contains("● 研究助理", t);
    bots.send_raw("不使用".as_bytes());
    bots.wait_screen_contains("(1/1)", t);
    bots.send_raw(b"\r");
    bots.wait_screen_contains("scripts · main", t);
    bots.send_command("/quit");
    assert!(bots.wait_exit(t).0.success());

    // A split terminal must still accept input underneath the model picker.
    let mut split = PtySession::spawn_with_opts(&env, &subdir, "zh-Hans", 32, 12);
    split.wait_screen_contains("输入消息…", t);
    split.send_command("/model");
    split.wait_screen_contains("筛选›", t);
    split.send_raw(b"coder");
    split.wait_screen_contains("筛选› coder", t);
    split.vt.assert_all_boxes_closed_and_aligned();
    split.send_raw(b"\x1b");
    split.wait_screen_contains("输入消息…", t);
    split.send_command("/quit");
    assert!(split.wait_exit(t).0.success());
}

// ============================================================================
// 7. Real Multi-Turn Chat in PTY: User Tint (No You), Full-Box Code, Tools,
//    Cautious Read-Only Bypass, Prefix Approval Grant, Pause Feedback, HTTP 500
// ============================================================================

#[cfg(unix)]
#[test]
fn tui_pty_real_multiturn_chat_user_tint_codeblock_tools_approvals_and_errors_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());

    assert!(Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .current_dir(&env.workspace)
        .status()
        .unwrap()
        .success());
    fs::write(env.workspace.join("demo.rs"), "fn main() {}\n").unwrap();

    // Queue Turn 1: read-only `bash("pwd")` (must NOT prompt!) -> Markdown reply with reasoning + Rust code block
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "call_ro_pwd".into(),
        name: "bash".into(),
        arguments: json!({ "command": "pwd" }),
    });
    mock.push_turn(MockSseTurn::Text {
        reasoning: Some("先确认当前目录，再给用户一个带中文注释的代码示例。".into()),
        text: "已完成目录检查，示例代码如下：\n\n```rust\nfn greet() {\n    println!(\"你好 Nola\");\n}\n```\n\n- 四边完整闭合".into(),
    });

    // Queue Turn 2: failing write bash (exit 128 + Operation not permitted -> prompts -> press `2` -> prefix grant!)
    // followed by second command with SAME `sh` prefix (must NOT re-prompt!) -> summary reply.
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "call_fail_128".into(),
        name: "bash".into(),
        arguments: json!({ "command": "sh -c 'echo \"fatal: Operation not permitted\" >&2; exit 128'" }),
    });
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "call_prefix_reuse".into(),
        name: "bash".into(),
        arguments: json!({ "command": "sh -c 'echo prefix_reuse_ok'" }),
    });
    mock.push_turn(MockSseTurn::Text {
        reasoning: None,
        text: "已确认沙箱报错并验证同类前缀免重复审批。".into(),
    });

    // Queue Turn 3: new write tool command -> user presses `3` (ReturnToInput) -> must show pause feedback, not blank!
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "call_pause_me".into(),
        name: "bash".into(),
        arguments: json!({ "command": "touch should_not_be_created.txt" }),
    });

    // Queue Turn 4: non-retryable HTTP 400 error -> must display red error & persist `turn_failed` event in SQLite!
    mock.push_turn(MockSseTurn::HttpError {
        status: 400,
        body: json!({"error": {"message": "mock upstream rejection"}}).to_string(),
    });

    let t = Duration::from_secs(12);
    let mut pty = PtySession::spawn_with_opts(&env, &env.workspace, "zh-Hans", 108, 34);
    pty.wait_screen_contains("输入消息…", t);

    // --- Turn 1 ---
    let _ = pty.send_command("帮我检查目录并展示代码");
    pty.wait_screen_contains("四边完整闭合", t);
    pty.vt.assert_minimalist_chrome();
    pty.vt
        .assert_user_message_tinted_without_you("帮我检查目录并展示代码");
    // Markdown fenced code block on 2D screen must be 4-side enclosed & aligned!
    pty.vt.assert_all_boxes_closed_and_aligned();
    // Collapsed thinking summary & informative read-only tool card (without approval modal!)
    let s1 = pty.vt.screen_text();
    assert!(
        s1.contains("已思考"),
        "expected collapsed thinking summary:\n{s1}"
    );
    assert!(
        s1.contains("✓ 运行命令") && s1.contains("pwd"),
        "expected readable tool card with command preview:\n{s1}"
    );
    assert!(
        !s1.contains("允许「"),
        "read-only `pwd` must NOT pop up approval modal:\n{s1}"
    );

    // --- Turn 2: only the cautious mode asks before a command that stays in the workspace ---
    let _ = pty.send_command("/allow cautious");
    pty.wait_screen_contains("谨慎", t);
    let _ = pty.send_command("测试失败命令和前缀授权");
    pty.wait_screen_contains("允许「运行命令」吗？", t);
    let modal_top = (0..pty.vt.rows)
        .find(|&r| pty.vt.row_text(r).contains("╭─ 允许「运行命令」吗？"))
        .unwrap();
    pty.vt.assert_boxes_from_row(modal_top);
    assert!(
        !pty.vt.screen_text().contains("[sha256:"),
        "approval modal must not show ugly [sha256:...] noise:\n{}",
        pty.vt.screen_text()
    );
    // Press `2` (Allow in session) -> failing exit 128 runs, then second `sh -c` runs WITHOUT re-prompting!
    let _ = pty.send_raw(b"2");
    pty.wait_screen_contains("已确认沙箱报错并验证同类前缀免重复审批", t);
    let s2 = pty.vt.screen_text();
    assert!(
        s2.contains("✗ 运行命令") && s2.contains("128") && s2.contains("Operation not permitted"),
        "failed bash exit 128 must render as red `✗ 运行命令` with stderr, not `OK bash`:\n{s2}"
    );
    pty.vt.assert_row_has_red_fg("✗ 运行命令");

    // Verify the model ACTUALLY received `sandbox_hint` in the subsequent chat request!
    let reqs = mock.chat_requests();
    let saw_sandbox_hint = reqs.iter().any(|r| {
        r.body
            .as_ref()
            .map(|b| b.to_string().contains("sandbox_hint"))
            .unwrap_or(false)
    });
    assert!(
        saw_sandbox_hint,
        "model must receive `sandbox_hint` on Operation not permitted!"
    );

    // --- Turn 3: press `3` (ReturnToInput) on Approval modal ---
    pty.wait_screen_contains("✓ 已完成 ·", t);
    let _ = pty.send_command("执行待拦截命令");
    pty.wait_screen_contains("允许「运行命令」吗？", t);
    let modal_top = (0..pty.vt.rows)
        .find(|&r| pty.vt.row_text(r).contains("╭─ 允许「运行命令」吗？"))
        .unwrap();
    pty.vt.assert_boxes_from_row(modal_top);
    // Every other process that lists the chats sees that this one waits for the person.
    let live = || env.run_json(&["sessions", "--json"])["sessions"][0]["live"].clone();
    let until = Instant::now() + t;
    while live()["waiting"] != true { assert!(Instant::now() < until, "another process must see the wait: {}", live()); }
    let _ = pty.send_raw(b"3");
    pty.wait_screen_contains("前暂停并回到输入框", t);
    pty.wait_screen_contains("◼ 已停止 ·", t);
    while !live().is_null() { assert!(Instant::now() < until, "a stopped chat must not look busy: {}", live()); }
    assert!(
        !env.workspace.join("should_not_be_created.txt").exists(),
        "paused command must not have executed"
    );

    // --- Turn 4: HTTP 400 -> red error rendered + `turn_failed` persisted in SQLite ---
    let _ = pty.send_command("触发上游报错测试");
    pty.wait_screen_contains("mock upstream rejection", t);
    pty.vt.assert_row_has_red_fg("mock upstream rejection");

    // Inspect SQLite directly to verify `turn_failed` event was persisted!
    let store = nola_store::Store::open(&env.db_path).expect("open test db");
    let sessions = store.list_sessions(5).expect("list sessions");
    assert!(!sessions.is_empty());
    let events = store
        .read_event_range(&sessions[0].id, 0, 500)
        .expect("list events");
    assert!(
        events.iter().any(|e| e.kind == "turn_failed"),
        "HTTP 500 turn failure must persist a `turn_failed` event; got kinds: {:?}",
        events.iter().map(|e| &e.kind).collect::<Vec<_>>()
    );
    let original = store.user_turn_for_edit(&sessions[0].id, None).unwrap().unwrap();
    assert_eq!(original.2, "触发上游报错测试");
    pty.send_command("/edit");
    pty.wait_screen_contains("回车重发", t);
    pty.send_raw(b"\x1b");
    pty.wait_screen_missing("回车重发", t);
    assert_eq!(store.user_turn_for_edit(&sessions[0].id, None).unwrap().unwrap(), original);
    mock.push_turn(MockSseTurn::Text { reasoning: None, text: "替换后的回复".into() });
    pty.send_command(&format!("/edit {}", original.0));
    pty.wait_screen_contains("回车重发", t);
    pty.send_raw(b"\x15"); // Ctrl-U clears the edited line.
    pty.send_command("重写这条消息");
    pty.wait_screen_contains("替换后的回复", t);
    let retained = store.read_event_range(&sessions[0].id, 0, 500).unwrap();
    assert!(!retained.iter().any(|row| row.kind == "turn_failed"));
    assert_eq!(store.user_turn_for_edit(&sessions[0].id,None).unwrap().unwrap().2,"重写这条消息");
    assert_eq!(store.list_sessions(5).unwrap().len(),sessions.len());
    let _ = pty.send_command("/quit");
    let (status, _) = pty.wait_exit(t);
    assert!(status.success());


}

// ============================================================================
// 8. `ask --help` / `chat --help` Zero-Session Invariant & Native `git add` E2E
// ============================================================================

#[test]
fn cli_help_never_creates_sessions_and_git_add_stage_e2e() {
    let env = IsolatedEnv::new();

    // 1. All help invocations must exit 0 without creating any DB sessions!
    for args in [
        &["--help"][..],
        &["tools", "--help"][..],
        &["unknown-command", "-h"][..],
        &["ask", "--help"][..],
        &["chat", "--help"][..],
        &["tui", "--help"][..],
    ] {
        let out = env
            .cmd()
            .arg("--db")
            .arg(&env.db_path)
            .args(args)
            .output()
            .expect("run help");
        assert!(
            out.status.success(),
            "nola {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    if env.db_path.exists() {
        let store = nola_store::Store::open(&env.db_path).expect("open db");
        assert!(
            store.list_sessions(20).unwrap().is_empty(),
            "help commands must NEVER create session records!"
        );
    }

    // A mistyped or misplaced command says where to go.
    for (typed, hint) in [("modle", "nola model"), ("goals", "/goal"), ("sesions", "nola sessions"), ("skills", "/skills"), ("zzzzzz", "nola run")] {
        let out = env.run(&[typed]);
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(!out.status.success() && said.contains(hint) && said.contains("nola --help"), "{typed}: {said}");
    }

    // Every other name in the help really runs the command.
    for (typed, said) in [("history", "\"sessions\""), ("models", "\"connections\""), ("room", "\"rooms\""), ("rooms", "\"rooms\""), ("experts", "\"experts\"")] {
        let out = env.run(&[typed, "--json"]);
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        assert!(out.status.success() && text.contains(said), "{typed}: {text}{}", String::from_utf8_lossy(&out.stderr));
    }

    // 2. Native `git` tool `add`/`stage` works cleanly in a real repo
    assert!(Command::new("git")
        .args(["-c", "init.defaultBranch=main", "init", "-q"])
        .current_dir(&env.workspace)
        .status()
        .unwrap()
        .success());
    fs::write(env.workspace.join("staged_via_tool.txt"), "hello stage\n").unwrap();

    let reg = nola_tools::ToolRegistry::with_builtin_tools();
    let ctx = nola_tools::ToolContext::new(&env.workspace);
    let add_res = reg.execute(
        "git",
        &ctx,
        json!({ "action": "add", "paths": ["staged_via_tool.txt"] }),
    );
    assert!(!add_res.is_error, "git add failed: {:?}", add_res.payload);
    let status_res = reg.execute("git", &ctx, json!({ "action": "status" }));
    assert!(
        status_res.payload.to_model_value()["output"]
            .as_str()
            .unwrap_or("")
            .contains("A  staged_via_tool.txt"),
        "expected file to be staged: {:?}",
        status_res.payload
    );
}

#[test]
fn cli_multi_agent_and_verify_cross_network_e2e() {
    let env = IsolatedEnv::new();

    // 1. `nola channel --help`, `nola verify --help`, `nola agent --help` all exit 0 cleanly
    for args in [
        &["channel", "--help"][..],
        &["verify", "--help"][..],
        &["agent", "--help"][..],
        &["relay", "--help"][..],
    ] {
        let out = env
            .cmd()
            .arg("--db")
            .arg(&env.db_path)
            .args(args)
            .output()
            .expect("run subcommand help");
        assert!(
            out.status.success(),
            "nola {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    // 2. `nola verify nodes --json` returns valid empty node list
    let nodes_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["verify", "nodes", "--json"])
        .output()
        .expect("run verify nodes");
    assert!(nodes_out.status.success(), "verify nodes stderr: {}", String::from_utf8_lossy(&nodes_out.stderr));
    let nodes_val: serde_json::Value = serde_json::from_slice(&nodes_out.stdout).expect("parse verify nodes json");
    assert_eq!(nodes_val["count"], json!(0));

    // 3. `nola verify pair --relay --os windows --cap gui --json` mints cross-OS worker pairing & auto-enables relay
    let pair_win_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["verify", "pair", "--relay", "--os", "windows", "--cap", "gui", "--json"])
        .output()
        .expect("run verify pair windows");
    assert!(pair_win_out.status.success(), "verify pair stderr: {}", String::from_utf8_lossy(&pair_win_out.stderr));
    let pair_win: serde_json::Value = serde_json::from_slice(&pair_win_out.stdout).expect("parse verify pair json");
    assert_eq!(pair_win["role"], json!("worker"));
    assert_eq!(pair_win["worker_os"], json!("windows"));
    assert_eq!(pair_win["enabled"], json!(true));
    let ps_cmd = pair_win["worker_powershell_command"].as_str().unwrap_or("");
    let posix_cmd = pair_win["worker_posix_command"].as_str().unwrap_or("");
    assert!(ps_cmd.contains("nola worker --relay-stdin --model-source host --cap gui"), "ps cmd: {ps_cmd}");
    assert!(posix_cmd.contains("nola worker --relay-stdin --model-source host --cap gui"), "posix cmd: {posix_cmd}");

    // 4. `nola relay pair --role worker --json` defaults to os="auto" (never host OS lock-in)
    let pair_auto_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["relay", "pair", "--role", "worker", "--json"])
        .output()
        .expect("run relay pair auto");
    assert!(pair_auto_out.status.success(), "relay pair auto stderr: {}", String::from_utf8_lossy(&pair_auto_out.stderr));
    let pair_auto: serde_json::Value = serde_json::from_slice(&pair_auto_out.stdout).expect("parse relay pair auto json");
    assert_eq!(pair_auto["worker_os"], json!("auto"));

    // 5. `nola agent status --json` and `nola agent room-create` + `nola agent rooms --json`
    let status_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["agent", "status", "--json"])
        .output()
        .expect("run agent status");
    assert!(status_out.status.success(), "agent status stderr: {}", String::from_utf8_lossy(&status_out.stderr));
    let status_val: serde_json::Value = serde_json::from_slice(&status_out.stdout).expect("parse agent status json");
    assert!(status_val["experts"].as_u64().unwrap_or(0) >= 1);

    let create_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["agent", "room-create", "--name", "CLI Cross-Net Room", "--json"])
        .output()
        .expect("run agent room-create");
    assert!(create_out.status.success(), "room-create stderr: {}", String::from_utf8_lossy(&create_out.stderr));
    let created: serde_json::Value = serde_json::from_slice(&create_out.stdout).expect("parse room-create json");
    let room_id = created["room"]["id"].as_str().or_else(|| created["id"].as_str()).expect("created room id");
    assert!(!room_id.is_empty());

    let rooms_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["agent", "rooms", "--json"])
        .output()
        .expect("run agent rooms");
    assert!(rooms_out.status.success());
    let rooms_val: serde_json::Value = serde_json::from_slice(&rooms_out.stdout).expect("parse agent rooms json");
    assert!(
        rooms_val["rooms"]
            .as_array()
            .is_some_and(|arr| arr.iter().any(|r| r["id"] == room_id)),
        "created room must appear in `nola agent rooms`"
    );
}

#[cfg(unix)]
#[test]
fn tui_btw_modal_promote_and_session_browser_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    mock.push_turn(MockSseTurn::Text {
        reasoning: None,
        text: "Main session reply stays clean.".into(),
    });
    mock.push_turn(MockSseTurn::Text {
        reasoning: None,
        text: "Pin prevents moving self-referential futures in memory.".into(),
    });
    env.write_and_apply_mock_config(&mock.v1_endpoint());

    // Seed an older session in a different workspace so `nola sessions list` & TUI browser test filtering + deletion
    let other_ws = env._root.path().join("other-repo");
    fs::create_dir_all(&other_ws).unwrap();
    {
        let store = nola_store::Store::open(&env.db_path).expect("open store");
        let now = nola_types::now_ms();
        store
            .upsert_session(&nola_types::Session {
                id: "sess-older-1111".into(),
                title: "架构设计与评审".into(),
                workspace_root: other_ws.to_string_lossy().to_string(),
                model_connection: Some("mock-openai".into()),
                model_id: Some("mock-gpt".into()),
                created_at_ms: now - 7_200_000,
                updated_at_ms: now - 7_200_000,
            })
            .expect("seed older session");
        store
            .append_event(
                "sess-older-1111",
                "chat_user",
                json!({"text": "请评审跨网中继架构设计文档"}),
                now - 7_200_000,
            )
            .expect("seed user event");
        store
            .upsert_session(&nola_types::Session {
                id: "sess-local-2222".into(),
                title: "本地工作区排障".into(),
                workspace_root: env.workspace.to_string_lossy().to_string(),
                model_connection: Some("mock-openai".into()),
                model_id: Some("mock-gpt".into()),
                created_at_ms: now - 120_000,
                updated_at_ms: now - 120_000,
            })
            .expect("seed local session");
        store
            .append_event(
                "sess-local-2222",
                "chat_user",
                json!({"text": "排查 MCP 启动耗时"}),
                now - 120_000,
            )
            .expect("seed local event");
    }

    // 1. Verify CLI `nola sessions list` table headers, UPDATED column, CJK title, --limit, -q, -w, and --json
    let list_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["sessions", "list"])
        .output()
        .expect("run sessions list");
    assert!(list_out.status.success(), "stderr: {}", String::from_utf8_lossy(&list_out.stderr));
    let table = String::from_utf8_lossy(&list_out.stdout);
    assert!(
        table.contains("ID") && table.contains("UPDATED") && table.contains("MSGS") && table.contains("MODEL") && table.contains("WORKSPACE") && table.contains("TITLE"),
        "expected upgraded table header, got:\n{table}"
    );
    assert!(table.contains("架构设计与评审") && table.contains("本地工作区排障"), "missing CJK titles:\n{table}");

    let search_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["sessions", "list", "-q", "架构", "--limit", "5"])
        .output()
        .expect("run sessions search");
    assert!(search_out.status.success());
    let search_text = String::from_utf8_lossy(&search_out.stdout);
    assert!(search_text.contains("架构设计与评审") && !search_text.contains("本地工作区排障"), "search filter failed:\n{search_text}");

    let ws_out = env
        .cmd()
        .arg("--db")
        .arg(&env.db_path)
        .args(["sessions", "list", "-w", env.workspace.to_str().unwrap(), "--json"])
        .output()
        .expect("run sessions workspace json");
    assert!(ws_out.status.success());
    let ws_json: serde_json::Value = serde_json::from_slice(&ws_out.stdout).expect("parse ws json");
    let ws_arr = ws_json["sessions"].as_array().expect("sessions array");
    assert_eq!(ws_arr.len(), 1);
    assert_eq!(ws_arr[0]["id"], json!("sess-local-2222"));
    assert_eq!(ws_arr[0]["model_id"], json!("mock-gpt"));

    // 2. Real PTY TUI: send a main turn, open interactive `/btw` modal, ask side question, promote via Ctrl+P,
    //    then open Ctrl+O Session Browser, inspect preview, copy ID (Ctrl+Y), and delete via two-step Ctrl+D!
    let t = Duration::from_secs(12);
    let mut pty = PtySession::spawn_with_opts(&env, &env.workspace, "zh_CN.UTF-8", 120, 34);
    pty.wait_for("nola", 0, t);
    pty.wait_for("›", 0, t);

    // Send first main conversation turn so current session exists in SQLite
    let m1 = pty.send_raw(b"Hello main turn\r");
    pty.wait_for("Main session reply stays clean.", m1, t);

    // Open empty `/btw` floating modal
    pty.wait_screen_contains("✓ 已完成 ·", t);
    let m2 = pty.send_raw(b"/btw\r");
    pty.wait_for("/btw›", m2, t);
    pty.wait_for("Ctrl+P", m2, t);

    // Ask side question inside `/btw` modal
    let m3 = pty.send_raw(b"What is Rust Pin?\r");
    pty.wait_for("Pin prevents moving self-referential futures", m3, t);

    // Copy side answer via Ctrl+Y (0x19)
    let m_copy = pty.send_raw(&[0x19]);
    pty.wait_for("✓", m_copy, t);

    // Promote side question into a formal persisted conversation via Ctrl+P (0x10)
    let m4 = pty.send_raw(&[0x10]);
    pty.wait_for("已将临时提问提升为正式会话", m4, t);

    // Verify promoted formal conversation exists in SQLite with both user question and assistant answer
    {
        let store = nola_store::Store::open(&env.db_path).expect("open store");
        let sessions = store.list_root_sessions(50).expect("list sessions");
        let promoted = sessions
            .iter()
            .find(|s| s.title.contains("What is Rust Pin?"))
            .expect("promoted formal conversation must be persisted in SQLite");
        let (msgs, _) = nola_app::web_api::reconstruct_v2_messages(&store, &promoted.id);
        assert!(msgs.len() >= 2, "promoted session must contain question + answer, got {msgs:?}");
    }

    // Open Ctrl+O (0x0f) Conversation Browser & inspect preview drawer + copy ID + two-step delete
    let m5 = pty.send_raw(&[0x0f]);
    pty.wait_for("会话列表", m5, t);
    pty.wait_for("Ctrl+D", m5, t);

    // Filter down to the older session "架构设计与评审"
    let m6 = pty.send_raw("架构".as_bytes());
    pty.wait_for("sess-old", m6, t);
    pty.wait_for("请评审跨网中继架构设计文档", m6, t);

    // Copy its session ID with Ctrl+Y (0x19)
    let m7 = pty.send_raw(&[0x19]);
    pty.wait_for("已复制会话 ID", m7, t);

    // Press Ctrl+D (0x04) once -> confirmation banner, press Ctrl+D again -> deletes from SQLite!
    let m8 = pty.send_raw(&[0x04]);
    pty.wait_for("确认删除", m8, t);
    let m9 = pty.send_raw(&[0x04]);
    pty.wait_for("已删除会话", m9, t);

    // Exit TUI cleanly
    let _ = pty.send_raw(&[0x1b]);
    std::thread::sleep(Duration::from_millis(120));
    let _ = pty.send_raw(b"/exit\r");
    let _ = pty.wait_exit(Duration::from_secs(5));

    // Confirm deleted session is gone from SQLite while local & promoted sessions remain intact
    let store = nola_store::Store::open(&env.db_path).expect("open store");
    assert!(store.get_session("sess-older-1111").unwrap().is_none(), "deleted session must be removed from SQLite");
    assert!(store.get_session("sess-local-2222").unwrap().is_some(), "unselected session must remain intact");
}

/// A reply that arrives a few characters at a time never shows Markdown syntax,
/// never changes a line above its end, and leaves a reader's place alone.
#[cfg(unix)]
#[test]
fn tui_live_reply_is_steady_while_it_streams_and_stops_e2e() {
    const REPLY: &str = "## 检查结果\n\n这是**“重点”**内容，运行**`cargo test`**即可，详见[使用文档](https://example.com/docs)。\n\n\
        1. 第一步\n   - 子项 alpha\n   - 子项 beta\n2. 第二步\n\n\
        | 名称 | 状态 |\n|:--|--:|\n| core | 完成 |\n| tui | 完成 |\n\n\
        ```rust\nfn main() {\n    let answer = 42;\n}\n```\n\n\
        能量 $E=mc^2$ 已写入报告，全部结束。";
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    mock.push_turn(MockSseTurn::LiveText(REPLY.into()));
    let long: String = (0..400).map(|n| format!("- 第 {n} 行说明\n")).collect();
    mock.push_turn(MockSseTurn::LiveText(long));

    let t = Duration::from_secs(15);
    let mut pty = PtySession::spawn_with_opts(&env, &env.workspace, "zh-Hans", 100, 44);
    pty.wait_screen_contains("输入消息…", t);
    let _ = pty.send_command("流式检查");
    pty.wait_screen_contains("Esc 停止", t);

    let mut frames: Vec<Vec<String>> = Vec::new();
    let deadline = Instant::now() + t;
    loop {
        pty.drain_once();
        if !pty.vt.updating_frame {
            // Between the title and the status row.
            let rows: Vec<String> = (2..38).map(|row| pty.vt.row_text(row).trim_end().to_string()).collect();
            if frames.last() != Some(&rows) { frames.push(rows); }
            if pty.vt.screen_text().contains("已完成") { break; }
        }
        assert!(Instant::now() < deadline, "reply did not finish:\n{}", pty.vt.screen_text());
        thread::sleep(Duration::from_millis(4));
    }
    assert!(frames.len() > 25, "reply appeared in {} steps only", frames.len());
    let mut shown: Vec<String> = Vec::new();
    for rows in &frames {
        let end = rows.iter().rposition(|row| !row.is_empty()).map_or(0, |row| row + 1);
        for row in &rows[..end] {
            let text = row.trim_start();
            for syntax in ["**", "``", "](", "$", "|"] {
                assert!(!text.contains(syntax), "raw `{syntax}` in `{row}`");
            }
            assert!(!text.starts_with('#') && !text.starts_with("- ") && text != "-", "raw block marker in `{row}`");
        }
        // The last rows are still being written.
        let settled = end.saturating_sub(4);
        for (at, before) in shown.iter().enumerate() {
            assert_eq!(&rows[at], before, "row {at} changed after it was finished");
        }
        if settled > shown.len() { shown = rows[..settled].to_vec(); }
    }
    let last = pty.vt.screen_text();
    for expected in ["检查结果", "这是“重点”内容", "使用文档 (https://example.com/docs)", "子项 beta", "│ core │ 完成 │", "let answer = 42;", "E=mc²", "全部结束"] {
        assert!(last.contains(expected), "missing `{expected}`:\n{last}");
    }
    pty.vt.assert_all_boxes_closed_and_aligned();

    // Reading further up while more text arrives, then stopping, keeps the place.
    let _ = pty.send_command("长回复");
    pty.wait_screen_contains("第 60 行说明", t);
    let _ = pty.send_raw(b"\x1b[5~");
    pty.wait_screen_contains("回到底部", t);
    let place = |pty: &PtySession| (3..30).map(|row| pty.vt.row_text(row).trim_end_matches(['│', '┃', ' ']).to_string()).collect::<Vec<_>>();
    let before = place(&pty);
    thread::sleep(Duration::from_millis(700));
    pty.drain_once();
    assert_eq!(place(&pty), before, "new text moved the reader");
    let _ = pty.send_raw(b"\x1b");
    pty.wait_screen_contains("已停止", t);
    assert_eq!(place(&pty), before, "stopping moved the reader");

    // One stray Ctrl+C does not close the conversation.
    let _ = pty.send_raw(b"\x03");
    pty.wait_screen_contains("再按一次 Ctrl+C 退出", t);
    let _ = pty.send_raw(b"\x03");
    let (status, _) = pty.wait_exit(t);
    assert!(status.success());
}

#[cfg(unix)]
#[test]
fn run_command_shows_steps_approval_and_formatted_reply_on_a_terminal_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    fs::write(env.workspace.join("notes.txt"), "one\ntwo\n").expect("write notes");
    let steps = |mock: &MockLlmServer| {
        mock.push_turn(MockSseTurn::ToolCall { call_id: "c1".into(), name: "read_file".into(), arguments: json!({"path": "notes.txt"}) });
        mock.push_turn(MockSseTurn::ToolCall { call_id: "c2".into(), name: "bash".into(), arguments: json!({"command": "sleep 1; mkdir -p build; rm -rf ./build"}) });
        mock.push_turn(MockSseTurn::LiveText("## 结果\n\n**全部通过**，见 `notes.txt`。".into()));
    };
    let t = Duration::from_secs(15);

    steps(&mock);
    let mut pty = PtySession::spawn_command(&env, &env.workspace, "zh-Hans", 90, 40, &["run", "检查"]);
    pty.wait_screen_contains("允许「运行命令」吗？", t);
    let asked = pty.vt.screen_text();
    assert!(asked.contains("✓ 读取文件  notes.txt"), "finished step is missing:\n{asked}");
    assert!(asked.contains("sleep 1; mkdir -p build; rm -rf ./build") && asked.contains("1 允许一次"), "{asked}");
    assert!(!asked.contains("· 读取文件") && !asked.contains("· 运行命令  "), "running line was left behind:\n{asked}");
    let _ = pty.send_raw(b"1");
    pty.wait_screen_contains("› 允许一次", t);
    pty.wait_screen_contains("全部通过，见 notes.txt。", t);
    let shown = pty.vt.screen_text();
    assert!(shown.contains("✓ 读取文件") && shown.contains("✓ 运行命令"), "the reply covered the steps:\n{shown}");
    assert!(!shown.contains("**") && !shown.contains("## ") && !shown.contains('`'), "raw Markdown:\n{shown}");
    let (status, _) = pty.wait_exit(t);
    assert!(status.success());

    // A pipe gets the words of the model and nothing else.
    mock.push_turn(MockSseTurn::ToolCall { call_id: "c3".into(), name: "read_file".into(), arguments: json!({"path": "notes.txt"}) });
    mock.push_turn(MockSseTurn::LiveText("## 结果\n\n**全部通过**".into()));
    assert_eq!(env.run_ok(&["run", "检查"]), "## 结果\n\n**全部通过**\n");
}

/// Dispatching, following, leaving and merging delegated work without any other client.
#[cfg(unix)]
#[test]
fn tui_dispatches_work_that_goes_on_without_it_e2e() {
    const AGENT: &str = r#"#!/bin/sh
[ "$1" = --version ] && { echo "2.0.0 (Claude Code)"; exit; }
read -r prompt
prompt=$(printf %s "$prompt" | sed 's/.*"content":"\([^"]*\)".*/\1/')
echo '{"type":"system","subtype":"init","session_id":"s1"}'
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"make"}}]}}'
sleep 3
echo "$prompt" > made.txt
echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":""}]}}'
echo '{"type":"result","result":"The form is split."}'
"#;
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    git(&env.workspace, &["init", "-q"]);
    git(&env.workspace, &["add", "-A"]);
    git(&env.workspace, &["commit", "-qm", "start"]);
    let agent = env.home.join("agent.sh");
    fs::write(&agent, AGENT).unwrap();
    fs::set_permissions(&agent, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let store = nola_store::Store::open(&env.db_path).unwrap();
    let suite = Arc::new(nola_modules::ModulesSuite::new(store.clone(), env.workspace.clone(), Some(env.home.clone())));
    nola_app::daemon::dispatch_command(&store, &suite, "execution_backend_profile_set", &json!({"backend_id": "claude_code", "custom_binary_path": agent})).unwrap();
    drop((suite, store));
    mock.push_turn(MockSseTurn::ToolCall { call_id: "c1".into(), name: "dispatch_external_work".into(), arguments: json!({"title": "结算页", "items": [
        {"title": "拆分表单", "backend": "claude_code", "prompt": "split it"}]}) });
    mock.push_turn(MockSseTurn::LiveText("已经开始。".into()));

    let t = Duration::from_secs(20);
    let mut pty = PtySession::spawn_with_opts(&env, &env.workspace, "zh-Hans", 110, 40);
    pty.wait_screen_contains("输入消息…", t);
    let _ = pty.send_command("派工");
    pty.wait_screen_contains("1. 拆分表单 · Claude Code", t);
    assert!(pty.vt.screen_text().contains("split it"), "an approval shows what the worker is told:\n{}", pty.vt.screen_text());
    let _ = pty.send_raw(b"1");
    pty.wait_screen_contains("1 个任务已开始", t);
    pty.wait_screen_contains("结算页", t); // One task needs no count.
    pty.wait_screen_contains("运行命令 · 1 步", t);
    // Leave at once. The worker goes on, and the next start knows its state.
    let _ = pty.send_command("/exit");
    let (status, _) = pty.wait_exit(t);
    assert!(status.success());

    let mut pty = PtySession::spawn_command(&env, &env.workspace, "zh-Hans", 110, 40, &["tui", "--resume"]);
    pty.wait_screen_contains("◆ 1. 拆分表单 · 待合并 · Claude Code · 1 个文件", t);
    let _ = pty.send_command("/tasks diff 1");
    pty.wait_screen_contains("+split it", t);
    let _ = pty.send_command("/tasks");
    pty.wait_screen_contains("任务 (1/1)", t);
    let _ = pty.send_raw(b"\r");
    pty.wait_screen_contains("查看改动", t);
    let _ = pty.send_raw(b"\r");
    pty.wait_screen_contains("已将“拆分表单”合并到项目。", t);
    pty.wait_screen_contains("已合并 · 1 个文件", t);
    assert_eq!(fs::read_to_string(env.workspace.join("made.txt")).unwrap(), "split it\n");
    let _ = pty.send_command("/exit");
    assert!(pty.wait_exit(t).0.success());
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = Command::new("git").current_dir(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "init.defaultBranch=main"]).args(args)
        .output().expect("run git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// All messages of a request, as the model reads them.
fn sent(request: &CapturedRequest) -> String { request.body.as_ref().expect("body")["messages"].to_string() }

fn fails(env: &IsolatedEnv, args: &[&str], reason: &str) {
    let out = env.run(args);
    let error = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(!out.status.success() && error.contains(reason), "nola {args:?} should fail with {reason:?}, got {:?}: {error}", out.status);
}

#[test]
fn project_instructions_reach_the_model_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    let repo = env.workspace.join("repo");
    let deep = repo.join("a/b");
    fs::create_dir_all(&deep).unwrap();
    git(&repo, &["init", "-q"]);
    fs::create_dir_all(env.home.join(".nola")).unwrap();
    fs::write(env.home.join(".nola/AGENTS.md"), "USER_RULE").unwrap();
    fs::write(env.workspace.join("AGENTS.md"), "OUTSIDE_RULE").unwrap();
    fs::write(repo.join("AGENTS.md"), "ROOT_RULE").unwrap();
    fs::write(repo.join("a/CLAUDE.md"), "MIDDLE_RULE").unwrap();
    fs::write(deep.join("AGENTS.md"), "SHADOWED_RULE").unwrap();
    fs::write(deep.join("AGENTS.override.md"), "CLOSEST_RULE").unwrap();
    let ask = |extra: &[&str]| {
        let mut args = vec!["run", "hello"];
        args.extend(extra);
        let out = env.cmd().args(&args).arg("--db").arg(&env.db_path).arg("--project").arg(&deep).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        sent(mock.chat_requests().last().unwrap())
    };

    let text = ask(&[]);
    let places: Vec<_> = ["USER_RULE", "ROOT_RULE", "MIDDLE_RULE", "CLOSEST_RULE"].iter().map(|rule| text.find(rule).expect(rule)).collect();
    assert!(places.is_sorted(), "general rules come first: {places:?}");
    assert!(!text.contains("SHADOWED_RULE") && !text.contains("OUTSIDE_RULE"));
    assert!(!ask(&["--no-tools"]).contains("ROOT_RULE"));

    // An edit applies at once, and a long file is cut with a note.
    fs::write(repo.join("AGENTS.md"), format!("EDITED_RULE {} THE_END", "x".repeat(40 * 1024))).unwrap();
    let text = ask(&[]);
    assert!(text.contains("EDITED_RULE") && text.contains("left out") && !text.contains("THE_END") && text.contains("CLOSEST_RULE") && text.contains("USER_RULE"));

    // A helper gets the same rules. After a move, the rules are those of the new project.
    let other = env.workspace.join("other");
    fs::create_dir_all(&other).unwrap();
    git(&other, &["init", "-q"]);
    fs::write(other.join("AGENTS.md"), "OTHER_RULE").unwrap();
    let before = mock.chat_requests().len();
    for (id, name, arguments) in [
        ("s0", "tool_search", json!({"query": "spawn_agent"})),
        ("s1", "spawn_agent", json!({"role": "Helper", "prompt": "HELPER_TASK"})),
    ] { mock.push_turn(MockSseTurn::ToolCall { call_id: id.into(), name: name.into(), arguments }); }
    mock.push_turn(MockSseTurn::Text { reasoning: None, text: "Helper is done.".into() });
    mock.push_turn(MockSseTurn::ToolCall { call_id: "s2".into(), name: "set_workspace".into(), arguments: json!({"path": other}) });
    let after = ask(&["--yes"]);
    let requests = mock.chat_requests();
    let helper = requests[before..].iter().map(sent).find(|text| text.contains("HELPER_TASK") && !text.contains("tool_search")).expect("helper request");
    assert!(helper.contains("CLOSEST_RULE") && helper.contains("USER_RULE"), "the helper lost a rule");
    assert!(after.contains("OTHER_RULE") && after.contains("USER_RULE") && !after.contains("CLOSEST_RULE"), "the rules did not follow the workspace");

    // A link must not show the model a file from elsewhere on the computer.
    #[cfg(unix)]
    {
        fs::write(env.workspace.join("private.txt"), "PRIVATE_TEXT").unwrap();
        fs::remove_file(repo.join("AGENTS.md")).unwrap();
        std::os::unix::fs::symlink(env.workspace.join("private.txt"), repo.join("AGENTS.md")).unwrap();
        assert!(!ask(&[]).contains("PRIVATE_TEXT"));
    }
}

#[test]
fn review_reads_the_requested_changes_and_writes_nothing_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    fails(&env, &["review"], "not in a Git repository");
    git(&env.workspace, &["init", "-q"]);
    git(&env.workspace, &["add", "."]);
    git(&env.workspace, &["commit", "-qm", "one"]);
    assert_eq!(env.run_ok(&["review"]).trim(), "No changes.");
    fails(&env, &["review", "--base", "nowhere"], "Git does not know 'nowhere'");
    fails(&env, &["review", "--base", "main", "--commit", "HEAD"], "only one of");
    assert!(mock.chat_requests().is_empty(), "a mistake must not cost a model call");

    fs::write(env.workspace.join("new.txt"), "new\n").unwrap();
    for (name, arguments) in [
        ("write_file", json!({"path": "made.txt", "content": "x"})),
        ("bash", json!({"command": "echo x > made.txt"})),
        ("bash", json!({"command": "git status --short"})),
    ] { mock.push_turn(MockSseTurn::ToolCall { call_id: format!("c-{}", mock.turns.lock().unwrap().len()), name: name.into(), arguments }); }
    mock.push_turn(MockSseTurn::Text { reasoning: None, text: "P1 new.txt:1".into() });
    assert_eq!(env.run_ok(&["review", "look at locks"]).trim(), "P1 new.txt:1");
    assert!(!env.workspace.join("made.txt").exists(), "a review changed files");
    let requests = mock.chat_requests();
    let text = sent(requests.last().unwrap());
    assert!(text.contains("uncommitted changes") && text.contains("look at locks"));
    assert_eq!(text.matches("this task is read-only").count(), 2, "{text}");
    assert!(text.contains("?? new.txt"), "reading Git must still work: {text}");

    env.run_ok(&["review", "--base=main"]);
    assert!(sent(mock.chat_requests().last().unwrap()).contains("since it left `main`"));
}

#[test]
fn command_line_manages_chats_and_mcp_servers_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    env.run_ok(&["run", "first question"]);
    let list = |args: &[&str]| env.run_json(args)["sessions"].as_array().unwrap().clone();
    let id = list(&["sessions", "--json"])[0]["id"].as_str().unwrap().to_owned();
    assert_eq!(env.run_json(&["sessions", "rename", &id[..8], "Plan", "B"])["title"], "Plan B");
    let copy = env.run_json(&["sessions", "fork", &id]);
    assert_eq!(copy["title"], "Plan B (2)");
    assert_eq!(env.run_json(&["sessions", "fork", copy["id"].as_str().unwrap()])["title"], "Plan B (3)");
    assert_eq!(env.run_json(&["sessions", "show", copy["id"].as_str().unwrap()])["message_count"], 2);
    env.run_json(&["sessions", "archive", &id]);
    assert!(!env.run_ok(&["sessions"]).contains(&id[..8]));
    assert!(env.run_ok(&["sessions", "--archived"]).contains(&id[..8]));
    assert!(list(&["sessions", "--json"]).iter().any(|s| s["id"] == *id && s["archived"] == true));
    env.run_json(&["sessions", "unarchive", &id]);
    assert!(env.run_ok(&["sessions"]).contains(&id[..8]));

    let server = env.workspace.join("server.py");
    fs::write(&server, r#"import sys, json, os
for line in sys.stdin:
    q = json.loads(line)
    if 'id' not in q: continue
    m = q['method']
    if m == 'initialize': r = {'protocolVersion': q['params']['protocolVersion'], 'capabilities': {'tools': {}}, 'serverInfo': {'name': 'demo', 'version': '1'}}
    elif m == 'tools/list': r = {'tools': [{'name': 'ping', 'description': 'Ping', 'annotations': {'readOnlyHint': True}, 'inputSchema': {'type': 'object', 'properties': {}}}]}
    else: r = {'content': [{'type': 'text', 'text': 'pong ' + os.environ['TOKEN']}]}
    print(json.dumps({'jsonrpc': '2.0', 'id': q['id'], 'result': r}), flush=True)
"#).unwrap();
    let path = server.to_str().unwrap();
    assert_eq!(env.run_json(&["mcp", "add", "demo", "--env", "TOKEN=secret-1", "--", "python3", path, "--url", "x"])["id"], "demo");
    let shown = env.run_ok(&["mcp", "list"]);
    assert!(shown.contains("TOKEN") && shown.contains("--url x") && !shown.contains("secret-1"), "{shown}");
    fails(&env, &["mcp", "add", "demo", "--", "x"], "already exists");
    fails(&env, &["mcp", "add", "empty"], "--url <address>");
    fails(&env, &["mcp", "remove", "nobody"], "not found");
    mock.push_turn(MockSseTurn::ToolCall { call_id: "m1".into(), name: "tool_search".into(), arguments: json!({"query": "ping"}) });
    mock.push_turn(MockSseTurn::ToolCall { call_id: "m2".into(), name: "mcp_demo_ping".into(), arguments: json!({}) });
    env.run_ok(&["run", "ping it", "--yes"]);
    assert!(sent(mock.chat_requests().last().unwrap()).contains("pong secret-1"));

    let checks = env.run_json(&["doctor"])["checks"].as_array().unwrap().clone();
    let state = |name: &str| checks.iter().find(|c| c["name"] == name).unwrap_or_else(|| panic!("{name}: {checks:?}"))["state"].clone();
    assert!(["database", "model", "connection", "mcp"].iter().all(|name| state(name) == "ok"), "{checks:?}");
    assert_eq!(env.run_json(&["mcp", "remove", "demo"])["removed"], true);
    // The id stays reserved, so old chats never reach another server by mistake.
    assert_eq!(env.run_json(&["mcp", "add", "demo", "--url", "https://example.com/mcp"])["id"], "demo-2");

    for shell in ["bash", "zsh", "fish"] {
        let script = env.run_ok(&["completion", shell]);
        assert!(script.contains("review") && script.contains("unarchive"), "{shell}: {script}");
    }
}

#[test]
fn a_misbehaving_provider_does_not_end_the_task_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    let chunk = |delta: Value, finish: Value| format!("data: {}\n\n", json!({"id": "r", "object": "chat.completion.chunk", "choices": [{"index": 0, "delta": delta, "finish_reason": finish}]}));
    let done = || mock.push_turn(MockSseTurn::Text { reasoning: None, text: "Done.".into() });

    // The stream breaks off, then one event is garbage. Only the finished reply is printed.
    mock.push_turn(MockSseTurn::Raw(chunk(json!({"content": "Half a sen"}), Value::Null)));
    mock.push_turn(MockSseTurn::Raw("data: {not json}\n\n".into()));
    done();
    assert_eq!(env.run_ok(&["run", "go"]), "Done.\n");

    // The model learns that its arguments were unreadable and can try again.
    let broken = json!({"tool_calls": [{"index": 0, "id": "b1", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\": \"a.t"}}]});
    mock.push_turn(MockSseTurn::Raw(format!("{}{}data: [DONE]\n\n", chunk(broken, Value::Null), chunk(json!({}), json!("tool_calls")))));
    done();
    assert_eq!(env.run_ok(&["run", "go"]), "Done.\n");
    assert!(sent(mock.chat_requests().last().unwrap()).contains("invalid_arguments"));

    // Nothing at all is a failure that the user hears about.
    for _ in 0..8 { mock.push_turn(MockSseTurn::Raw(format!("{}data: [DONE]\n\n", chunk(json!({}), json!("stop"))))); }
    fails(&env, &["run", "go"], "empty reply");
    mock.turns.lock().unwrap().clear();

    // A used-up quota does not come back in a few seconds.
    let before = mock.chat_requests().len();
    mock.push_turn(MockSseTurn::HttpError { status: 429, body: json!({"error": {"code": "insufficient_quota", "message": "You exceeded your current quota"}}).to_string() });
    assert!(!env.run(&["run", "go"]).status.success());
    assert_eq!(mock.chat_requests().len(), before + 1);
}

#[cfg(unix)]
#[test]
fn run_reads_piped_text_and_commands_never_wait_for_the_keyboard_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    let pipe = |args: &[&str], text: &str| {
        let mut child = env.cmd().args(args).arg("--db").arg(&env.db_path).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), text.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        sent(mock.chat_requests().last().unwrap())
    };
    let text = pipe(&["run", "explain this"], "PIPED_LINE");
    assert!(text.contains("explain this") && text.contains("<stdin>") && text.contains("PIPED_LINE"));
    let text = pipe(&["run", "-"], "ONLY_PIPED");
    assert!(text.contains("ONLY_PIPED") && !text.contains("<stdin>"));

    let started = Instant::now();
    mock.push_turn(MockSseTurn::ToolCall { call_id: "k1".into(), name: "bash".into(), arguments: json!({"command": "read answer; echo got=[$answer]"}) });
    let mut pty = PtySession::spawn_command(&env, &env.workspace, "en", 90, 30, &["run", "ask", "--yes"]);
    pty.wait_screen_contains("Default mock reply.", Duration::from_secs(20));
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(sent(mock.chat_requests().last().unwrap()).contains("got=[]"));
}

#[cfg(unix)]
#[test]
fn tui_runs_commands_searches_history_and_copies_the_chat_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    fs::write(env.workspace.join("AGENTS.md"), "TERMINAL_RULE").unwrap();
    env.run_ok(&["run", "remember the alpha plan"]);
    let t = Duration::from_secs(15);
    let mut pty = PtySession::spawn_with_opts(&env, &env.workspace, "en", 110, 36);
    pty.wait_screen_contains("Ctrl+R", t);

    // The output of a command goes along with the next message, and only with that one.
    let _ = pty.send_command("!echo total-$((40+2)); exit 3");
    pty.wait_screen_contains("total-42", t);
    pty.wait_screen_contains("[exit 3]", t);
    let mark = pty.send_command("what happened");
    pty.wait_for("Default mock reply.", mark, t);
    let text = sent(mock.chat_requests().last().unwrap());
    assert!(text.contains("total-42") && text.contains("[exit 3]") && text.contains("TERMINAL_RULE"), "{text}");
    let _ = pty.send_command("!sleep 60");
    pty.wait_screen_contains("$ sleep 60", t);
    let stopped = Instant::now();
    thread::sleep(Duration::from_millis(300));
    let _ = pty.send_raw(b"\x1b");
    pty.wait_screen_contains("cancelled", t);
    pty.wait_screen_missing("Attached: $ sleep", t);
    let _ = pty.send_command("!echo free-$((1+1))");
    pty.wait_screen_contains("free-2", t);
    assert!(stopped.elapsed() < Duration::from_secs(10), "Esc did not stop the command");
    let _ = pty.send_command("/attach clear");

    // Messages of earlier chats can be found again.
    let _ = pty.send_raw(b"\x12");
    pty.wait_screen_contains("Earlier messages", t);
    let _ = pty.send_raw(b"alpha");
    pty.wait_screen_contains("(1/1)", t);
    let _ = pty.send_raw(b"\r");
    pty.wait_screen_missing("Earlier messages", t);
    pty.wait_screen_contains("remember the alpha plan", t);

    // With the window in the background, the terminal signals the end of a turn.
    let _ = pty.send_raw(b"\x1b[O");
    let bells = pty.raw_log.iter().filter(|b| **b == 7).count();
    let mark = pty.send_raw(b"\r");
    pty.wait_for("Default mock reply.", mark, t);
    let deadline = Instant::now() + t;
    while pty.raw_log.iter().filter(|b| **b == 7).count() == bells {
        assert!(Instant::now() < deadline, "no signal at the end of the turn");
        pty.drain_once();
        thread::sleep(Duration::from_millis(25));
    }
    let _ = pty.send_raw(b"\x1b[I");

    let _ = pty.send_command("/fork Side path");
    pty.wait_screen_contains("Copied to Side path.", t);
    let _ = pty.send_command("/rename Better name");
    pty.wait_screen_contains("Renamed to Better name", t);
    let _ = pty.send_command("/status");
    pty.wait_screen_contains("Project instructions: AGENTS.md", t);
    let _ = pty.send_command("/archive");
    pty.wait_screen_contains("Archived.", t);
    // A second Esc opens the last message to edit it.
    let _ = pty.send_raw(b"\x1b");
    pty.wait_screen_contains("Press Esc again", t);
    let _ = pty.send_raw(b"\x1b");
    pty.wait_screen_contains("Enter to resend", t);
    pty.wait_screen_contains("› remember the alpha plan", t);
    let _ = pty.send_raw(b"\x1b");
    pty.wait_screen_missing("Enter to resend", t);
    let _ = pty.send_command("/exit");
    let (status, _) = pty.wait_exit(t);
    assert!(status.success());
    let all = env.run_json(&["sessions", "--json"])["sessions"].as_array().unwrap().clone();
    assert!(all.iter().any(|s| s["title"] == "Better name" && s["archived"] == true), "{all:?}");
}

#[cfg(unix)]
#[test]
fn plans_and_goals_start_the_work_from_the_terminal_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    let t = Duration::from_secs(15);
    let mut pty = PtySession::spawn_with_opts(&env, &env.workspace, "en", 110, 36);
    pty.wait_screen_contains("Ask anything", t);

    // Nothing to approve yet.
    let _ = pty.send_command("/plan approve");
    pty.wait_screen_contains("No saved plan in this conversation.", t);

    // `/plan <task>` plans the task, and approving the plan starts it.
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "p1".into(), name: "propose_agent_plan".into(),
        arguments: json!({"title": "Greeting", "content": "1. Write greeting.txt"}),
    });
    mock.push_turn(MockSseTurn::Text { reasoning: None, text: "The plan is ready.".into() });
    let _ = pty.send_command("/plan write a greeting");
    pty.wait_screen_contains("The plan is ready.", t);
    assert!(sent(mock.chat_requests().last().unwrap()).contains("write a greeting"));
    let _ = pty.send_command("/plan show");
    pty.wait_screen_contains("Status  Waiting for approval", t);
    pty.wait_screen_contains("1. Write greeting.txt", t);
    mock.push_turn(MockSseTurn::Text { reasoning: None, text: "Working on it now.".into() });
    pty.wait_screen_contains("✓ Done ·", t);
    let _ = pty.send_command("/plan approve");
    pty.wait_screen_contains("Working on it now.", t);
    pty.wait_screen_contains("✓ Done ·", t);

    // Approved while the reply still writes its last words, the work follows in the same reply.
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "p2".into(), name: "propose_agent_plan".into(),
        arguments: json!({"title": "Farewell", "content": "1. Write farewell.txt"}),
    });
    mock.push_turn(MockSseTurn::LiveText(format!("LAST WORDS {}", "and so on ".repeat(60))));
    mock.push_turn(MockSseTurn::ToolCall {
        call_id: "w1".into(), name: "write_file".into(),
        arguments: json!({"path": "farewell.txt", "content": "bye"}),
    });
    mock.push_turn(MockSseTurn::Text { reasoning: None, text: "The farewell is written.".into() });
    let _ = pty.send_command("/plan write a farewell");
    pty.wait_screen_contains("LAST WORDS", t);
    let _ = pty.send_command("/plan approve");
    pty.wait_screen_contains("The farewell is written.", t);
    pty.wait_screen_contains("✓ Done ·", t);
    assert_eq!(fs::read_to_string(env.workspace.join("farewell.txt")).unwrap(), "bye");

    // `/goal <objective>` sets the goal and works on it. A wrong id does neither.
    let _ = pty.send_command("/goal run the tests and fix them");
    pty.wait_screen_contains("Goal set: run the tests and fix them", t);
    pty.wait_screen_contains("run the tests and fix them: ", t);
    assert!(mock.chat_requests().iter().any(|request| sent(request).contains("goal_complete")), "nothing worked on the goal");
    let _ = pty.send_command("/goals");
    pty.wait_screen_contains("• run the tests and fix them", t);
    let _ = pty.send_command("/goal pause 1234");
    pty.wait_screen_contains("Goal '1234' not found.", t);
    let _ = pty.send_command("/exit");
    assert!(pty.wait_exit(t).0.success());

    // Without a screen to choose on, the command lists the conversations.
    let mut child = env.cmd().arg("tui").arg("--db").arg(&env.db_path).current_dir(&env.workspace)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"/resume\n/exit\n").unwrap();
    let piped = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&piped.stdout).into_owned();
    assert!(piped.status.success() && text.contains("write a greeting"), "{text}{}", String::from_utf8_lossy(&piped.stderr));
}

#[cfg(unix)]
#[test]
fn a_reply_cut_off_by_a_crash_stays_in_the_chat_e2e() {
    let env = IsolatedEnv::new();
    let mock = MockLlmServer::start();
    env.write_and_apply_mock_config(&mock.v1_endpoint());
    let t = Duration::from_secs(15);
    let kill = |pty: &mut PtySession| {
        pty.child.kill().unwrap();
        while pty.child.try_wait().unwrap().is_none() {
            pty.drain_once();
            thread::sleep(Duration::from_millis(10));
        }
    };
    let long = |mark: &str| MockSseTurn::LiveText(format!("{mark} {}", "and so on ".repeat(400)));

    let pump = |pty: &mut PtySession, dur: Duration| {
        let deadline = Instant::now() + dur;
        while Instant::now() < deadline {
            pty.drain_once();
            thread::sleep(Duration::from_millis(25));
        }
    };

    // A reply is stored every two seconds while it arrives.
    let stored = Duration::from_millis(2500);

    // The terminal dies in the middle of a reply. It says so when it comes back.
    mock.push_turn(long("BEGINNING"));
    let mut pty = PtySession::spawn_with_opts(&env, &env.workspace, "en", 110, 36);
    pty.wait_screen_contains("Ask anything", t);
    let _ = pty.send_command("tell me a story");
    pty.wait_screen_contains("and so on and so on", t);
    pump(&mut pty, stored);
    kill(&mut pty);
    let id = env.run_json(&["sessions", "--json"])["sessions"][0]["id"].as_str().unwrap().to_owned();
    let mut pty = PtySession::spawn_command(&env, &env.workspace, "en", 110, 36, &["tui", "--resume"]);
    pty.wait_screen_contains("Nola closed before this reply was finished.", t);
    pty.wait_screen_contains("and so on", t);
    let _ = pty.send_command("/exit");
    assert!(pty.wait_exit(t).0.success());
    let shown = env.run_json(&["sessions", "show", &id]);
    assert_eq!(shown["message_count"], 2, "{shown}");

    // `nola run` dies. The next message closes that turn first, exactly once.
    mock.push_turn(long("SECOND"));
    let mut pty = PtySession::spawn_command(&env, &env.workspace, "en", 110, 36, &["run", "again", "--session", &id]);
    pty.wait_screen_contains("and so on and so on", t);
    pump(&mut pty, stored);
    kill(&mut pty);
    env.run_ok(&["run", "go on", "--session", &id]);
    let request = sent(mock.chat_requests().last().unwrap());
    assert!(request.contains("BEGINNING") && request.contains("SECOND") && request.contains("go on"), "the model lost the cut replies");
    let shown = env.run_json(&["sessions", "show", &id]);
    assert_eq!(shown["message_count"], 6, "{shown}");

    // A failed request is a failure and not a crash.
    mock.push_turn(MockSseTurn::HttpError { status: 400, body: json!({"error": {"message": "rejected"}}).to_string() });
    assert!(!env.run(&["run", "bad", "--session", &id]).status.success());
    env.run_ok(&["run", "fine", "--session", &id]);
    let shown = env.run_json(&["sessions", "show", &id]);
    let cut = shown["events"].as_array().unwrap().iter().filter(|event| event["payload"]["stop_reason"] == "interrupted").count();
    assert_eq!(cut, 2, "{shown}");
}
