// SPDX-License-Identifier: Apache-2.0
//! Real HTTP Host, daemon and native clients sharing an isolated v2 store.
use super::{isolated_conversation_web, openai_e2e_config, ChildGuard};
use nola_store::Store;
use reqwest::{
    blocking::{Client, Response},
    Method,
};
use serde_json::{json, Value};
use std::time::Duration;

struct Host {
    process: ChildGuard,
    http: Client,
    base: String,
    store: Store,
    suite: std::sync::Arc<nola_modules::ModulesSuite>,
    root: tempfile::TempDir,
}

const OWNER: &str = "a1e298b0-948a-41eb-ab99-52bcd1e554d9";
const OTHER: &str = "bf5d778e-d439-4ffc-8172-050d5c062063";
const KEY: &str = "X-Nola-Handoff-Key";

impl Host {
    fn new(live: bool) -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().canonicalize().unwrap();
        let ws = home.join("work");
        std::fs::create_dir(&ws).unwrap();
        let db = home.join("chat.db");
        let store = Store::open(&db).unwrap();
        nola_app::config::bind_store_vault_path(&store, &home.join("vault.json")).unwrap();
        let config = if live {
            openai_e2e_config()
        } else {
            Default::default()
        };
        nola_app::config::save_applied_config(&store, &config).unwrap();
        let now = nola_types::now_ms();
        for (id, title) in [(OWNER, "接力验收"), (OTHER, "另一会话")] {
            store
                .upsert_session(&nola_types::Session {
                    id: id.into(),
                    title: title.into(),
                    workspace_root: ws.to_string_lossy().into_owned(),
                    model_connection: None,
                    model_id: None,
                    created_at_ms: now,
                    updated_at_ms: now,
                })
                .unwrap();
        }
        let suite = nola_modules::ModulesSuite::new(store.clone(), ws.clone(), Some(home.clone()));
        let (process, http, base) = isolated_conversation_web(&home, &db, &ws);
        Self {
            process,
            http,
            base,
            store,
            suite: std::sync::Arc::new(suite),
            root,
        }
    }
    fn restart(&mut self) {
        self.process.0.kill().unwrap();
        self.process.0.wait().unwrap();
        let home = self.root.path().canonicalize().unwrap();
        (self.process, self.http, self.base) =
            isolated_conversation_web(&home, &home.join("chat.db"), &home.join("work"));
    }
    fn url(&self, owner: &str, path: &str) -> String {
        format!("{}/api/chat/conversations/{owner}/{path}", self.base)
    }
    fn api(&self, method: Method, owner: &str, path: &str) -> reqwest::blocking::RequestBuilder {
        self.http
            .request(method, self.url(owner, path))
            .header("Origin", &self.base)
    }
    fn get(&self, path: &str) -> Value {
        self.http
            .get(self.url(OWNER, path))
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .unwrap()
    }
    fn lease(&self, action: &str, key: &str) -> Response {
        self.api(Method::POST, OWNER, "handoff")
            .header(KEY, key)
            .json(&json!({"action":action}))
            .send()
            .unwrap()
    }
    fn local(&self, rid: &str, name: &str, args: Value) -> Value {
        nola_app::daemon::handle_envelope(
            &self.store,
            &self.suite,
            &json!({
                "protocol_version":1,"client_id":"mac-application","request_id":rid,
                "command":{"type":name,"arguments":args}
            }),
        )
    }
    fn append(&self, kind: &str, payload: Value) {
        self.store
            .append_event(OWNER, kind, payload, 50_000)
            .unwrap();
    }
    fn events(&self, id: &str) -> Vec<nola_types::SessionEvent> {
        let nola_store::EventPage::Events(rows) = self.store.events_after(id, 0, 150).unwrap()
        else {
            panic!("unexpected resync")
        };
        rows
    }
}

#[test]
fn real_host_handoff_across_processes() {
    let mut host = Host::new(false);
    let first = nola_types::new_id();
    let second = nola_types::new_id();
    let barrier = std::sync::Barrier::new(2);
    let race = |key: &str| {
        barrier.wait();
        host.lease("acquire", key).status().as_u16()
    };
    let (a, b) = std::thread::scope(|s| {
        let other = s.spawn(|| race(&second));
        (race(&first), other.join().unwrap())
    });
    let (winner, loser) = match (a, b) {
        (200, 409) => (&first, &second),
        (409, 200) => (&second, &first),
        other => panic!("unexpected owners {other:?}"),
    };
    let status = host.get("handoff");
    assert_eq!(status["active"], true);
    assert_eq!(status["owned"], false);
    assert!(!status.to_string().contains(winner));
    assert!(!host
        .store
        .list_kv_prefix("conversation_handoff:")
        .unwrap()
        .iter()
        .any(|(_, v)| v.to_string().contains(winner)));
    for action in ["release", "renew"] {
        assert_eq!(host.lease(action, loser).status(), 409);
    }
    assert_eq!(
        host.api(Method::POST, OWNER, "handoff")
            .header(KEY, winner)
            .json(&json!({"action":"renew","expected_host_id":"another-host"}))
            .send()
            .unwrap()
            .status(),
        409
    );
    let upper = OWNER.to_ascii_uppercase();
    for (method, op, body) in [
        (Method::PATCH, "runtime-state", json!({"draft_text":"冲突"})),
        (Method::POST, "queue", json!({"content":"不能排队"})),
        (
            Method::POST,
            "messages",
            json!({"content":"不能派发","stream":true}),
        ),
        (Method::POST, "cancel", json!({})),
        (
            Method::POST,
            "side-question",
            json!({"question":"不能访问"}),
        ),
    ] {
        let reply = host.api(method, &upper, op).json(&body).send().unwrap();
        assert_eq!(reply.status(), 409, "{op}");
    }
    let guarded = host.local(
        "blocked",
        "conversation_control_patch",
        json!({"conversation_id":OWNER,"patch":{"draft_text":"冲突"}}),
    );
    assert!(
        guarded.to_string().contains("conversation_locked"),
        "{guarded}"
    );
    assert_eq!(
        host.http
            .get(host.url(OWNER, "transcript"))
            .send()
            .unwrap()
            .status(),
        409
    );
    host.api(Method::PATCH, OTHER, "runtime-state")
        .json(&json!({"draft_text":"不影响其他会话"}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap();
    host.api(Method::PATCH, OWNER, "runtime-state")
        .header(KEY, winner)
        .json(&json!({"draft_text":"手机草稿"}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap();
    host.restart();
    assert_eq!(host.get("handoff")["active"], true);
    assert!(host.lease("renew", winner).status().is_success());
    assert!(host.lease("release", winner).status().is_success());
    assert_eq!(host.get("handoff")["active"], false);
    let late = host
        .api(Method::PATCH, OWNER, "runtime-state")
        .header(KEY, winner)
        .json(&json!({"draft_text":"过期写入"}))
        .send()
        .unwrap();
    assert_eq!(late.status(), 409);
    assert_eq!(host.get("runtime-state")["draft_text"], "手机草稿");
    let ok = host.local(
        "restored",
        "conversation_control_patch",
        json!({"conversation_id":OWNER,"patch":{"draft_text":"桌面继续"}}),
    );
    assert_eq!(ok["status"], "committed", "{ok}");
    assert_eq!(host.get("runtime-state")["draft_text"], "桌面继续");
}

#[test]
fn real_host_handoff_expiration_after_disconnect() {
    let host = Host::new(false);
    let key = nola_types::new_id();
    let grant: Value = host
        .lease("acquire", &key)
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let ttl = grant["ttl_ms"].as_u64().unwrap();
    assert!((59_000..=60_000).contains(&ttl));
    std::thread::sleep(Duration::from_millis(ttl + 200));
    assert_eq!(host.get("handoff")["active"], false);
    assert_eq!(host.lease("renew", &key).status(), 409);
    assert!(host
        .lease("acquire", &nola_types::new_id())
        .status()
        .is_success());
}

#[test]
fn real_host_queue_handoff_and_cross_process_admission() {
    use nola_app::daemon::dispatch_command;
    use reqwest::Method;
    let mut host = Host::new(false);
    let args = json!({"conversation_id": OWNER});
    let first = dispatch_command(
        &host.store,
        &host.suite,
        "conversation_queue_enqueue",
        &json!({"conversation_id":OWNER, "content":"来自电脑"}),
    )
    .unwrap();
    let key = nola_types::new_id();
    assert!(host.lease("acquire", &key).status().is_success());
    let second: Value = host
        .api(Method::POST, OWNER, "queue")
        .header(KEY, &key)
        .json(&json!({"content":"来自手机"}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(second["queued_messages"][0], first["item"]);
    assert_ne!(second["item"]["id"], first["item"]["id"]);
    let denied = dispatch_command(&host.store, &host.suite, "conversation_queue_pop", &args);
    assert_eq!(denied.unwrap_err().0, "conversation_locked");
    assert!(host.lease("release", &key).status().is_success());
    host.restart();
    let local =
        |command, params: &Value| dispatch_command(&host.store, &host.suite, command, params);
    let snapshot = local("conversation_runtime_snapshot", &args).unwrap();
    assert_eq!(snapshot["queued_messages"], second["queued_messages"]);
    assert_eq!(
        host.get("runtime-snapshot")["queued_messages"],
        snapshot["queued_messages"]
    );
    let claim = |runner: &str, action: &str| {
        json!({
            "conversation_id":OWNER, "queued_message_id":first["item"]["id"],
            "submission_id":runner, "action":action, "content":"来自电脑"
        })
    };
    let phone = |action: &str| {
        host.api(Method::POST, OWNER, "queue/admission")
            .json(&claim("phone", action))
            .send()
            .unwrap()
            .status()
            .as_u16()
    };
    let barrier = std::sync::Barrier::new(2);
    let (desktop, mobile) = std::thread::scope(|s| {
        let remote = s.spawn(|| {
            barrier.wait();
            phone("reserve")
        });
        barrier.wait();
        let result = local("conversation_queue_admission", &claim("desktop", "reserve"));
        (result, remote.join().unwrap())
    });
    match (desktop, mobile) {
        (Ok(_), 409) => {
            assert_eq!(phone("commit"), 409);
            local("conversation_queue_admission", &claim("desktop", "commit")).unwrap();
        }
        (Err(("queued_message_stale", _)), 200) => {
            assert!(local("conversation_queue_admission", &claim("desktop", "commit")).is_err());
            assert_eq!(phone("commit"), 200);
        }
        outcome => panic!("unexpected queue owners: {outcome:?}"),
    }
    let list = host.get("runtime-snapshot")["queued_messages"].clone();
    assert_eq!(list, json!([second["item"]]));
    let popped = local("conversation_queue_pop", &args).unwrap();
    assert_eq!(popped["item"], second["item"]);
    assert_eq!(host.get("runtime-snapshot")["queued_messages"], json!([]));
    assert!(host
        .store
        .get_kv(&format!("session_queue:{OWNER}"))
        .unwrap()
        .is_none());
}

#[test]
fn real_host_transcript_utf8_revision_and_side_failure() {
    let host = Host::new(false);
    let long = "示例👩🏽‍💻\n界面验收\t".repeat(3000);
    host.append("chat_user", json!({"content":format!("开头{long}尾部")}));
    host.append(
        "chat_assistant",
        json!({"content":"结束标志","reasoning":"内部思考不可见",
        "toolCalls":[{"name":"read_file","output":"命令输出不可见"}]}),
    );
    let path = "transcript?locale=zh-Hans&limit=65536";
    let first = host.get(path);
    let revision = first["revision"].as_u64().unwrap();
    assert_eq!(first["has_more"], true);
    let mut page = first.clone();
    let mut content = String::new();
    loop {
        let chunk = page["text"].as_str().unwrap();
        assert!(!chunk.is_empty() && chunk.len() <= 65536);
        content.push_str(chunk);
        let offset = page["next_offset"].as_u64().unwrap();
        assert_eq!(content.len() as u64, offset);
        if page["has_more"] != true {
            break;
        }
        page = host.get(&format!("{path}&offset={offset}&revision={revision}"));
        assert_eq!(page["revision"], revision);
    }
    assert!(content.contains(&format!("开头{long}尾部")));
    assert!(content.ends_with("结束标志\n"));
    assert!(!content.contains("不可见"));
    let initial = host.events(OWNER).len();
    let question = host.local(
        "ephemeral",
        "conversation_side_question",
        json!({
            "conversation_id":OWNER, "question":"临时提问不落盘", "locale":"zh-Hans"
        }),
    );
    assert!(
        question.to_string().contains("side_question_unavailable"),
        "{question}"
    );
    assert!(host
        .store
        .get_kv("cmd_receipt:ephemeral")
        .unwrap()
        .is_none());
    assert_eq!(host.events(OWNER).len(), initial);
    host.append("chat_user", json!({"content":"新增消息"}));
    let offset = first["next_offset"].as_u64().unwrap();
    let changed = host
        .http
        .get(host.url(
            OWNER,
            &format!("{path}&offset={offset}&revision={revision}"),
        ))
        .send()
        .unwrap();
    assert_eq!(changed.status(), 409);
}

#[test]
fn real_host_history_tool_aliases_exclude_private_events_and_handoffs() {
    let host = Host::new(false);
    let protected = "PrivateCanaryShouldNotBeReturned";
    let token = format!("sk-{}", nola_types::new_id().replace('-', ""));
    host.append(
        "chat_user",
        json!({"content":format!("DeliveryCanary {token}")}),
    );
    host.append(
        "chat_assistant",
        json!({"content":"Delivered","reasoning":protected,
        "toolCalls":[{"name":"read_file","output":protected}]}),
    );
    host.append("tool_result", json!({"content":protected}));
    host.append("chat_user", json!({"content":"示例👩🏽‍💻".repeat(4096)}));
    let registry = host.suite.tool_registry();
    let ctx =
        nola_tools::ToolContext::new(&host.suite.workspace_root).with_session_id(OTHER.to_owned());
    let recall = |args| registry.execute("conversation_recall", &ctx, args);
    let read = json!({"action":"read_range","session_id":OWNER});
    let search = json!({"action":"search","query":"DeliveryCanary","scope_id":OWNER});
    for args in [&read, &search] {
        let result = recall(args.clone());
        assert!(!result.is_error, "{:?}", result.payload);
        let value = serde_json::to_string(&result.payload).unwrap();
        assert!(value.contains("DeliveryCanary"));
        assert!(value.len() < nola_tools::DEFAULT_SPILL_THRESHOLD_BYTES);
        assert!(!value.contains(protected) && !value.contains(&token));
    }
    let excluded = recall(json!({"action":"search","query":"DeliveryCanary"}));
    assert!(!excluded.is_error);
    assert!(!serde_json::to_string(&excluded.payload)
        .unwrap()
        .contains(&token));
    let key = nola_types::new_id();
    host.lease("acquire", &key).error_for_status().unwrap();
    for args in [&read, &search] {
        assert!(recall(args.clone()).is_error);
    }
    host.lease("release", &key).error_for_status().unwrap();
    assert!(!recall(read.clone()).is_error);
    for id in [OTHER, OWNER] {
        let change = |allow| {
            nola_app::daemon::dispatch_command(
                &host.store,
                &host.suite,
                "set_conversation_access",
                &json!({"conversation_id":id,"group":"memory","allowed":allow}),
            )
            .unwrap()
        };
        change(false);
        assert!(recall(read.clone()).is_error);
        change(true);
        assert!(!recall(read.clone()).is_error);
    }
}

#[test]
#[ignore = "billable OpenAI API, requires NOLA_E2E_OPENAI=1 and OPENAI_API_KEY"]
fn real_openai_side_question_and_approved_history_by_id() {
    use std::io::{BufRead, BufReader};
    let host = Host::new(true);
    let marker = format!("RIVER-{}-QA", 1000 + nola_types::now_ms().rem_euclid(9000));
    let secret = "private-only-handoff-canary";
    host.append(
        "chat_user",
        json!({"content":format!("The exact delivery marker for this job is {marker}.")}),
    );
    host.append(
        "chat_assistant",
        json!({"content":"Delivery noted.","reasoning":secret}),
    );
    host.api(Method::PATCH, OWNER, "runtime-state")
        .json(&json!({"draft_text":"主草稿"}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap();
    let before = host.events(OWNER).len();
    let answer:Value=host.api(Method::POST,OWNER,"side-question").timeout(Duration::from_secs(90))
        .json(&json!({"question":"Only repeat the exact delivery marker in this thread.","locale":"en"}))
        .send().unwrap().error_for_status().unwrap().json().unwrap();
    assert!(answer["answer"].as_str().unwrap().contains(&marker));
    assert!(!answer.to_string().contains(secret));
    assert_eq!(host.events(OWNER).len(), before);
    assert_eq!(host.get("runtime-state")["draft_text"], "主草稿");

    // Two genuinely independent Hosts share the same WAL. Only the Host
    // with the outstanding approval can safely transfer this active turn.
    let home = host.root.path().canonicalize().unwrap();
    let (_peer, peer, peer_base) =
        isolated_conversation_web(&home, &home.join("chat.db"), &home.join("work"));
    let takeover = |client: &Client, base: &str, action: &str, key: &str| {
        client
            .post(format!("{base}/api/chat/conversations/{OTHER}/handoff"))
            .header("Origin", base)
            .header(KEY, key)
            .json(&json!({"action":action}))
            .send()
            .unwrap()
    };
    let key = nola_types::new_id();
    let contender = nola_types::new_id();
    let prompt=format!("Use the conversation_history tool once with conversation_id {OWNER} to read the conversation I selected. Return only the exact delivery marker, including all uppercase letters, digits and hyphens. Do not use any other tool.");
    let queued: Value = host
        .api(Method::POST, OTHER, "queue")
        .json(&json!({"content":prompt}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let response=host.api(Method::POST,OTHER,"messages").header("Accept","text/event-stream")
        .timeout(Duration::from_secs(120))
        .json(&json!({"content":prompt,"queued_message_id":queued["item"]["id"],"stream":true,"language":"en","permission_profile":"workspace_auto"}))
        .send().unwrap().error_for_status().unwrap();
    let mut seen = Vec::new();
    let mut answer = String::new();
    let mut approved = false;
    let mut resolved = false;
    for line in BufReader::new(response).lines() {
        let line = line.unwrap();
        assert!(!line.contains(secret));
        let Some(raw) = line.strip_prefix("data:") else {
            continue;
        };
        let Ok(frame) = serde_json::from_str::<Value>(raw.trim()) else {
            continue;
        };
        let kind = frame["type"].as_str().unwrap_or_default();
        seen.push(kind.to_owned());
        match kind {
            "permission_requested" => {
                assert!(!approved);
                assert_eq!(frame["tool"], "conversation_history");
                assert!(frame["arguments"].to_string().contains(OWNER));
                let denied: Value = takeover(&peer, &peer_base, "acquire", &contender)
                    .json()
                    .unwrap();
                assert_eq!(denied["error"], "conversation_busy");
                takeover(&host.http, &host.base, "acquire", &key)
                    .error_for_status()
                    .unwrap();
                let snap: Value = host
                    .api(Method::GET, OTHER, "runtime-snapshot")
                    .header(KEY, &key)
                    .send()
                    .unwrap()
                    .error_for_status()
                    .unwrap()
                    .json()
                    .unwrap();
                assert!(!snap["pending_interactions"].as_array().unwrap().is_empty());
                assert_eq!(snap["queued_messages"], json!([]));
                let decision = json!({"request_id":frame["request_id"],"decision":"allow_once","allow":true,"scope":"once"});
                assert_eq!(
                    host.api(Method::POST, OTHER, "permission")
                        .json(&decision)
                        .send()
                        .unwrap()
                        .status(),
                    409
                );
                host.api(Method::POST, OTHER, "permission")
                    .header(KEY, &key)
                    .json(&decision)
                    .send()
                    .unwrap()
                    .error_for_status()
                    .unwrap();
                approved = true;
            }
            "permission_resolved" => {
                resolved = frame["allowed"] == true;
            }
            "text_delta" => answer.push_str(frame["delta"].as_str().unwrap_or_default()),
            "error" => panic!("turn error after {seen:?}"),
            _ => {}
        }
    }
    assert!(
        approved && resolved && seen.iter().any(|s| s == "tool_finished"),
        "{seen:?}"
    );
    assert!(answer.contains(&marker), "missing marker after {seen:?}");
    let rows = host.events(OTHER);
    assert!(rows.iter().any(|row| row.payload["toolCalls"]
        .to_string()
        .contains("conversation_history")));
    assert_eq!(
        rows.iter()
            .filter(|row| row.kind == "chat_user" && row.payload["content"] == prompt)
            .count(),
        1
    );
    assert!(rows
        .iter()
        .all(|row| !row.payload.to_string().contains(secret)));
    takeover(&host.http, &host.base, "release", &key)
        .error_for_status()
        .unwrap();
    takeover(&peer, &peer_base, "acquire", &contender)
        .error_for_status()
        .unwrap();
    takeover(&peer, &peer_base, "release", &contender)
        .error_for_status()
        .unwrap();
}
