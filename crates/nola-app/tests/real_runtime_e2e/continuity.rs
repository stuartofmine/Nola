// SPDX-License-Identifier: AGPL-3.0-only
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
fn real_host_provider_delete_preserves_other_defaults_and_clears_its_own() {
    let host = Host::new(false);
    let call = |cmd: &str, args: Value| {
        nola_app::daemon::dispatch_command(&host.store, &host.suite, cmd, &args)
    };
    let model = |args: Value| call("model", args).unwrap();
    let setting = || call("get_product_setting", json!({"key":"chat.default_model"})).unwrap();
    let api = || -> Value {
        host.http
            .get(format!("{}/api/model-profiles", host.base))
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .unwrap()
    };
    for id in ["main", "spare"] {
        let imported = model(json!({
            "type": "import_connection", "expected_revision": 0, "enable_models": true,
            "input": {"id":id, "display_name":id, "base_url":format!("https://{id}.invalid/v1"),
                      "protocols":["chat_completions"], "source":"manual", "enabled":true},
            "models": [{"model_id":format!("{id}-chat"), "protocol":"chat_completions"}]
        }));
        assert_eq!(imported["revision"], 1);
    }
    let rows = model(json!({"type":"list_profiles"}));
    let profile = rows["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|profile| profile["model_name"] == "main-chat")
        .unwrap();
    let value = json!({"version":1, "selection":{"kind":"profile","profile_id":profile["id"]}});
    call(
        "put_product_setting_checked",
        json!({"key":"chat.default_model","value":value}),
    )
    .unwrap();
    let original = setting();
    assert_eq!(original["value"], value);
    assert!(api().to_string().contains("main-chat"));
    let delete = |id, revision| {
        call(
            "model",
            json!({"type":"delete_connection","id":id,"expected_revision":revision}),
        )
    };
    assert_eq!(delete("main", 0).unwrap_err().0, "revision_conflict");
    assert_eq!(delete("spare", 1).unwrap()["removed_profiles"], 1);
    assert_eq!(setting(), original);
    assert_eq!(delete("main", 1).unwrap()["removed_profiles"], 1);
    let updated = setting();
    assert_eq!(
        updated["revision"],
        original["revision"].as_u64().unwrap() + 1
    );
    assert_eq!(
        updated["value"],
        json!({"version":1,"selection":{"kind":"automatic"}})
    );
    assert_eq!(
        serde_json::from_str::<Value>(updated["value_json"].as_str().unwrap()).unwrap(),
        updated["value"]
    );
    assert_eq!(
        call(
            "put_product_setting_checked",
            json!({
                "key":"chat.default_model","value":value,"expected_revision":original["revision"]
            })
        )
        .unwrap_err()
        .0,
        "revision_conflict"
    );
    assert!(model(json!({"type":"list_profiles"}))["profiles"]
        .as_array()
        .unwrap()
        .is_empty());
    assert!(!api().to_string().contains("main-chat"));

    // Native clients also remove individual profiles or replace the set of
    // paired computer profiles. Both paths must account for the same choice.
    let id = "web-backend:paired";
    let web = json!({
        "id": id, "provider":"web", "runtime":"web_backend", "display_name":"Desktop",
        "model_name":"paired", "enabled":true, "selected":true, "parameters_json":"{}",
        "source_json":json!({"baseURL":host.base}).to_string()
    });
    for individual in [true, false] {
        let saved = model(json!({"type":"upsert_profile", "expected_revision":0, "input":web}));
        let revision = saved["revision"].as_u64().unwrap();
        let chosen = json!({"version":1, "selection":{"kind":"profile","profile_id":id}});
        call("put_product_setting_checked", json!({
            "key":"chat.default_model", "expected_revision":setting()["revision"], "value":chosen
        })).unwrap();
        let before = setting()["revision"].as_u64().unwrap();
        if individual {
            assert_eq!(
                model(json!({"type":"delete_profile","id":id,"expected_revision":revision})),
                true
            );
        } else {
            let replaced = model(json!({
                "type":"replace_profiles", "provider":"web", "runtime":"web_backend",
                "expected_revisions":{(id):revision}, "profiles":[]
            }));
            assert_eq!(replaced["count"], 0);
        }
        let automatic = setting();
        assert_eq!(automatic["revision"], before + 1);
        assert_eq!(automatic["value"]["selection"]["kind"], "automatic");
    }
}

#[test]
fn real_host_handoff_directory_selection_and_paging() {
    let host = Host::new(false);
    let call = |cmd: &str, args: Value| {
        nola_app::daemon::dispatch_command(&host.store, &host.suite, cmd, &args).unwrap()
    };
    let bot = call(
        "bot_upsert",
        json!({"name": "文案校对", "mobile_accessible": true}),
    );
    let bot_id = &bot["bot"]["id"];
    assert!(bot_id.is_string());
    let prototype = host.store.get_session(OWNER).unwrap().unwrap();
    host.store.with_write_tx(|tx| {
        tx.set_kv("agent_settings", &json!({"host_name":"工作室电脑"}))?;
        tx.set_kv(&format!("conv_meta:{OWNER}"), &json!({
            "botName":"旧名","botId":bot_id,"isPinned":true,"titleSource":"manual",
            "botAvatarImage":"A".repeat(240_000), "preview":"preview-hidden-on-other-device"
        }))?;
        tx.set_kv(&format!("conv_settings:{OTHER}"), &json!({
            "bot_id":bot_id, "bot_name":"配对端的助手", "executionHostBinding":{"id":"a-different-machine"},
            "draft_text":"not-a-title"
        }))?;
        for id in ["peer:private", "auto-private", "not/a/route", "child", "automation-record"] {
            tx.upsert_session(&nola_types::Session {
                id:id.into(), updated_at_ms:prototype.updated_at_ms+1, ..prototype.clone()
            })?;
        }
        tx.set_kv("conv_meta:automation-record",&json!({"origin":"automation"}))?;
        for n in 1..=501 {
            tx.upsert_session(&nola_types::Session {
                id:format!("recent-{n}"), title:format!("验收第 {n} 题"),
                updated_at_ms:prototype.updated_at_ms-n, ..prototype.clone()
            })?;
        }
        Ok(())
    }).unwrap();
    nola_store::conversation_access::bind_child(&host.store, "child", OWNER).unwrap();
    let path = format!("{}/api/chat/conversations", host.base);
    let get = |offset: i64| -> Value {
        host.http
            .get(format!(
                "{path}?handoff_only=true&limit=500&offset={offset}"
            ))
            .send()
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .unwrap()
    };
    let list = get(0);
    assert_eq!(list["host_name"], "工作室电脑");
    assert_eq!(list["has_more"], true);
    let rows = list["conversations"].as_array().unwrap();
    assert_eq!(rows.len(), 500);
    assert_eq!(rows[0]["id"], OWNER);
    assert_eq!(rows[0]["isPinned"], true);
    assert_eq!(rows[0]["botName"], "文案校对");
    assert_eq!(rows[0]["workspace_display_name"], "work");
    assert_eq!(rows[1]["id"], OTHER);
    assert_eq!(rows[1]["botName"], "配对端的助手");
    assert_eq!(rows[2]["id"], "recent-1");
    let raw = list.to_string();
    assert!(raw.len() < 180_000, "{} bytes", raw.len());
    for unexpected in [
        "preview-hidden",
        "not-a-title",
        "workspace_root",
        "botAvatar",
        "settings_json",
        "model_connection",
        "executionHostBinding",
        "tokenUsage",
        "session_state",
    ] {
        assert!(!raw.contains(unexpected), "unexpected {unexpected}");
    }
    assert!(!host.get("handoff")["active"].as_bool().unwrap());
    let older = get(500);
    assert_eq!(older["has_more"], false);
    assert_eq!(older["conversations"].as_array().unwrap().len(), 3);
    assert_eq!(older["conversations"][0]["id"], "recent-499");
    assert_eq!(older["conversations"][2]["id"], "recent-501");
    let local = call(
        "list_root_conversations",
        json!({"query":{"handoff_only":true,"limit":500,"offset":500}}),
    );
    assert_eq!(local, older);
    let mobile = |epoch: &str| {
        host.http.post(&path).header("Origin",&host.base)
            .json(&json!({"operation":"list","handoff_only":true,"limit":500,
                         "expected_host_id":list["source_host_id"],"expected_source_store_epoch":epoch}))
            .send().unwrap()
    };
    assert_eq!(mobile("different-store").status(), 409);
    let epoch = list["source_store_epoch"].as_str().unwrap();
    assert_eq!(mobile(epoch).json::<Value>().unwrap()["result"], list);
    let key = nola_types::new_id();
    assert_eq!(
        host.api(Method::POST, OWNER, "handoff")
            .header(KEY, &key)
            .json(&json!({"action":"acquire","expected_source_store_epoch":"stale"}))
            .send()
            .unwrap()
            .status(),
        409
    );
    assert_eq!(host.lease("acquire", &key).status(), 200);
    let locked = &get(0)["conversations"][0]["handoff"];
    assert_eq!(locked["active"], true);
    assert_eq!(locked.as_object().unwrap().len(), 2);
    let standard: Value = host
        .http
        .get(format!("{path}?header_only=true&limit=2"))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert_eq!(standard["conversations"][0]["id"], OWNER);
    assert_eq!(standard["conversations"][0]["preview"], "");
    assert_eq!(host.lease("release", &key).status(), 200);
    assert!(get(0)["conversations"][0].get("handoff").is_none());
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
    let delete = |h: &Host| {
        h.http
            .delete(format!("{}/api/chat/conversations/{upper}", h.base))
            .header("Origin", &h.base)
    };
    assert_eq!(delete(&host).send().unwrap().status(), 409);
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

    // A delayed request from a released phone must not delete the resumed chat.
    assert_eq!(
        delete(&host).header(KEY, winner).send().unwrap().status(),
        409
    );
    assert_eq!(host.get("runtime-state")["draft_text"], "桌面继续");
    assert!(host.lease("acquire", loser).status().is_success());
    assert_eq!(
        delete(&host).header(KEY, winner).send().unwrap().status(),
        409
    );
    let result = delete(&host).header(KEY, loser).send().unwrap();
    assert_eq!(result.status(), 200);
    assert_eq!(result.json::<Value>().unwrap()["deleted"], true);
    assert!(host.store.get_session(OWNER).unwrap().is_none());
    assert!(host.store.conversation_deleted(OWNER).unwrap());
    assert!(host
        .store
        .list_kv_prefix("conversation_handoff:")
        .unwrap()
        .is_empty());
    assert!(host.store.get_session(OTHER).unwrap().is_some());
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

#[test]
fn real_host_handoff_bot_conversation_mobile_e2e() {
    use std::io::BufRead as _;
    use std::sync::{Arc, Mutex};

    let captured_requests: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    let captured_for_server = Arc::clone(&captured_requests);
    let mock_llm = tiny_http::Server::http("127.0.0.1:0").expect("bind mock llm");
    let llm_port = mock_llm.server_addr().to_ip().unwrap().port();
    std::thread::spawn(move || {
        while let Ok(mut req) = mock_llm.recv() {
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            if let Ok(parsed) = serde_json::from_str::<Value>(&body) {
                captured_for_server.lock().unwrap().push(parsed);
            }
            let sse = concat!(
                "data: {\"id\":\"chatcmpl-bot-handoff\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"HANDOFF_BOT_OK\"},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"chatcmpl-bot-handoff\",\"object\":\"chat.completion.chunk\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            let resp = tiny_http::Response::from_string(sse).with_header(
                tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"text/event-stream"[..]).unwrap(),
            );
            let _ = req.respond(resp);
        }
    });

    let root = tempfile::tempdir().unwrap();
    let home = root.path().canonicalize().unwrap();
    let ws = home.join("work");
    std::fs::create_dir_all(&ws).unwrap();
    let db = home.join("bot-handoff.db");
    let store = Store::open(&db).unwrap();
    nola_app::config::bind_store_vault_path(&store, &home.join("vault.json")).unwrap();
    let cfg: nola_app::config::AppliedConfig = serde_json::from_value(json!({
        "llm": {
            "default_model": { "connection": "mock", "model": "default-model" },
            "connections": [{
                "id": "mock",
                "protocol": "chat_completions",
                "endpoint": format!("http://127.0.0.1:{llm_port}/v1"),
                "api_key": "sk-mock-handoff",
                "models": [
                    { "id": "default-model" },
                    { "id": "bot-dedicated-model" }
                ]
            }]
        }
    }))
    .unwrap();
    nola_app::config::save_applied_config(&store, &cfg).unwrap();
    let suite = std::sync::Arc::new(nola_modules::ModulesSuite::new(
        store.clone(),
        ws.clone(),
        Some(home.clone()),
    ));
    let call = |cmd: &str, args: Value| {
        nola_app::daemon::dispatch_command(&store, &suite, cmd, &args).unwrap()
    };

    // Create a desktop Bot with default `mobile_accessible: false` and a dedicated model + soul marker.
    let created_bot = call(
        "bot_upsert",
        json!({
            "name": "桌面研究助手",
            "model_override": "mock:bot-dedicated-model",
            "enabled": true,
            "mobile_accessible": false
        }),
    );
    let bot_id = created_bot["bot"]["id"].as_str().unwrap().to_string();
    let soul_marker = "BOT_SOUL_HANDOFF_MARKER_9472";
    let existing_soul = call("bot_doc_read", json!({"bot_id": bot_id, "doc": "soul.md"}))["content"]
        .as_str()
        .unwrap()
        .to_string();
    call(
        "bot_doc_write",
        json!({
            "bot_id": bot_id,
            "doc": "soul.md",
            "expected_content": existing_soul,
            "content": format!("{existing_soul}\n- Always remember {soul_marker}\n")
        }),
    );
    let conv_res = call("bot_conversation_create", json!({"bot_id": bot_id}));
    let conv_id = conv_res["conversation_id"].as_str().unwrap().to_string();

    // Start real HTTP `nola server` with an explicit access token so mobile relay ingress auth applies.
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_nola"));
    cmd.args(["server", "--json", "--host", "127.0.0.1", "--port", "0"])
        .env("NOLA_DB_PATH", &db)
        .env("NOLA_PROJECT_ROOT", &ws)
        .env("NOLA_CLI_PROJECT_ROOT", &ws)
        .env("NOLA_VAULT_PATH", home.join("vault.json"))
        .env("HOME", &home)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    let mut child = cmd.spawn().expect("spawn real nola server");
    let stdout = child.stdout.take().expect("server stdout");
    let mut reader = std::io::BufReader::new(stdout);
    let mut line = String::new();
    let handshake: Value = loop {
        line.clear();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
            if v.get("origin").is_some() && v.get("access_token").is_some() {
                break v;
            }
        }
    };
    let _guard = ChildGuard(child);
    let base = handshake["origin"].as_str().unwrap().to_string();
    let token = handshake["access_token"].as_str().unwrap().to_string();
    let http = Client::builder().timeout(Duration::from_secs(15)).build().unwrap();

    // Helper: authenticated paired mobile request (relay ingress on loopback).
    let mobile_req = |method: Method, path: &str| {
        http.request(method, format!("{base}{path}"))
            .bearer_auth(&token)
            .header("X-Nola-Relay-Ingress", "1")
            .header("Accept-Language", "zh-Hans")
    };

    // 1. Without handoff, mobile_accessible=false STILL blocks direct mobile Bots list, messages, and context.
    let mobile_bots: Value = mobile_req(Method::GET, "/api/bots?mobile_only=true")
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    assert!(
        !mobile_bots["bots"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["id"] == bot_id),
        "mobile_accessible=false Bot must remain hidden from mobile Bots directory"
    );
    let direct_msg = mobile_req(Method::POST, &format!("/api/chat/conversations/{conv_id}/messages"))
        .json(&json!({"content": "direct without handoff"}))
        .send()
        .unwrap();
    assert_eq!(direct_msg.status().as_u16(), 403);
    let direct_ctx = mobile_req(Method::GET, &format!("/api/bots/context/latest?conversation_id={conv_id}"))
        .send()
        .unwrap();
    assert_eq!(direct_ctx.status().as_u16(), 403);

    // 2. Handoff directory exposes botId, botName, and botEnabled for the host Bot conversation.
    let dir: Value = mobile_req(Method::POST, "/api/chat/conversations")
        .json(&json!({"operation": "list", "handoff_only": true}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let host_id = dir["source_host_id"].as_str().unwrap().to_string();
    let bot_row = dir["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == conv_id)
        .expect("bot conversation in handoff directory");
    assert_eq!(bot_row["botId"], bot_id);
    assert_eq!(bot_row["botName"], "桌面研究助手");
    assert_eq!(bot_row["botEnabled"], true);

    // 3. Acquire handoff lease and send a message from paired mobile — must succeed with Bot soul + model!
    let handoff_key = nola_types::new_id();
    mobile_req(Method::POST, &format!("/api/chat/conversations/{conv_id}/handoff"))
        .header(KEY, &handoff_key)
        .json(&json!({"action": "acquire", "expected_host_id": host_id}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap();

    let sse_resp = mobile_req(Method::POST, &format!("/api/chat/conversations/{conv_id}/messages"))
        .header(KEY, &handoff_key)
        .header("Accept", "text/event-stream")
        .json(&json!({
            "content": "请汇报你的身份",
            "conversationId": conv_id,
            "execution_backend": "nola",
            "expected_host_id": host_id,
            "stream": true
        }))
        .send()
        .unwrap();
    let sse_status = sse_resp.status().as_u16();
    let sse_text = sse_resp.text().unwrap();
    assert_eq!(sse_status, 200, "handoff mobile turn on host Bot must succeed: {sse_text}");
    assert!(sse_text.contains("HANDOFF_BOT_OK"), "missing streamed bot reply: {sse_text}");

    let reqs = captured_requests.lock().unwrap();
    assert!(!reqs.is_empty(), "mock LLM must receive request");
    assert_eq!(reqs[0]["model"].as_str(), Some("bot-dedicated-model"));
    assert!(
        reqs[0].to_string().contains(soul_marker),
        "handed-off Bot turn must inject Bot soul.md into LLM request"
    );
    drop(reqs);

    // Handoff holder can also inspect Bot context diagnostics.
    let handoff_ctx = mobile_req(Method::GET, &format!("/api/bots/context/latest?conversation_id={conv_id}"))
        .header(KEY, &handoff_key)
        .send()
        .unwrap();
    assert_eq!(handoff_ctx.status().as_u16(), 200);

    // 4. Pause the Bot: directory reflects botEnabled=false, prepare AND messages both reject with 403 bot_paused (localized!).
    call(
        "bot_upsert",
        json!({"id": bot_id, "name": "桌面研究助手", "enabled": false}),
    );
    let paused_dir: Value = mobile_req(Method::POST, "/api/chat/conversations")
        .json(&json!({"operation": "list", "handoff_only": true}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .unwrap();
    let paused_row = paused_dir["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == conv_id)
        .unwrap();
    assert_eq!(paused_row["botEnabled"], false);

    let sub_id = nola_types::new_id();
    let prepare_paused = mobile_req(Method::POST, &format!("/api/chat/conversations/{conv_id}"))
        .header(KEY, &handoff_key)
        .json(&json!({
            "operation": "prepare",
            "expected_host_id": host_id,
            "identity": {
                "source_host_id": host_id,
                "conversation_id": conv_id,
                "submission_id": sub_id,
                "client_id": "android-test",
                "user_message_id": sub_id,
                "assistant_message_id": format!("{sub_id}:assistant")
            },
            "request": {"content": "hello paused"}
        }))
        .send()
        .unwrap();
    assert_eq!(prepare_paused.status().as_u16(), 403);
    let prepare_body: Value = prepare_paused.json().unwrap();
    assert_eq!(prepare_body["error"], "bot_paused");
    assert!(
        prepare_body["message"].as_str().unwrap_or_default().contains("暂停"),
        "expected zh-Hans localized pause message, got: {prepare_body}"
    );
    // Verify no stuck Prepared receipt was persisted.
    assert!(store
        .get_kv(&format!("remote_sub_server_receipt:{conv_id}:{sub_id}"))
        .unwrap()
        .is_none());

    let msg_paused = mobile_req(Method::POST, &format!("/api/chat/conversations/{conv_id}/messages"))
        .header(KEY, &handoff_key)
        .json(&json!({"content": "hello paused", "expected_host_id": host_id}))
        .send()
        .unwrap();
    assert_eq!(msg_paused.status().as_u16(), 403);
    let msg_paused_body: Value = msg_paused.json().unwrap();
    assert_eq!(msg_paused_body["error"], "bot_paused");
    assert!(msg_paused_body["message"].as_str().unwrap_or_default().contains("暂停"));

    // 5. Release handoff cleanly.
    mobile_req(Method::POST, &format!("/api/chat/conversations/{conv_id}/handoff"))
        .header(KEY, &handoff_key)
        .json(&json!({"action": "release", "expected_host_id": host_id}))
        .send()
        .unwrap()
        .error_for_status()
        .unwrap();
}
