// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::test_support::TestAppEnv;

fn ok(store: &Store, suite: &ModulesSuite, cmd: &str, args: &Value) -> Value {
    dispatch_command(store, suite, cmd, args)
        .unwrap_or_else(|e| panic!("daemon '{cmd}' failed: {e:?}"))
}

fn room_ok(store: &Store, suite: &ModulesSuite, args: &Value) -> Value {
    dispatch_agent_room_command(store, suite, args)
        .unwrap_or_else(|e| panic!("agent_room failed: {e:?}"))
}

#[test]
fn daemon_model_agent_room_and_top_level_gap_commands_work() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    // 1. Model domain commands
    let acct = ok(&store, &suite, "model", &json!({"operation": "save_account", "id": "acct-1", "label": "Work"}));
    assert_eq!(acct["ok"], true);
    assert_eq!(acct["id"], "acct-1");

    let conn = ok(&store, &suite, "model", &json!({
            "operation": "save_connection",
            "id": "conn-1",
            "endpoint": "https://example.invalid/v1",
            "protocol": "siwc_responses",
            "models": ["gpt-5"]
        }));
    assert_eq!(conn["ok"], true);

    let cap = ok(&store, &suite, "model", &json!({
            "operation": "set_connection_capability_override",
            "connection_id": "conn-1",
            "model_id": "gpt-5",
            "capabilities": {"reasoning": true}
        }));
    assert_eq!(cap["ok"], true);

    let catalog = ok(&store, &suite, "model", &json!({
            "operation": "refresh_connection_catalog",
            "connection_id": "conn-1",
            "models": ["gpt-5", "gpt-5-mini"]
        }));
    assert_eq!(catalog["models"].as_array().unwrap().len(), 2);

    let cfg_models = ok(&store, &suite, "model", &json!({
            "operation": "configure_connection_models",
            "connection_id": "conn-1",
            "enabled_model_ids": ["conn-1:gpt-5"],
            "selected_model_id": "conn-1:gpt-5"
        }));
    assert_eq!(cfg_models["ok"], true);

    // 2. Agent room create + submission lifecycle
    let room = room_ok(&store, &suite, &json!({"command": {"type": "create", "id": "room-1", "name": "War Room"}}));
    assert_eq!(room["room"]["id"], "room-1");

    let sub = room_ok(&store, &suite, &json!({"command": {"type": "submit", "room_id": "room-1", "content": "Review PR"}}));
    let sub_id = sub["submission_id"].as_str().unwrap().to_string();

    let got_sub = room_ok(&store, &suite, &json!({"command": {"type": "submission", "submission_id": sub_id}}));
    assert_eq!(got_sub["submission_id"], sub_id);

    let subs = room_ok(&store, &suite, &json!({"command": {"type": "submissions", "room_id": "room-1"}}));
    assert_eq!(subs.as_array().unwrap().len(), 1);

    let sel = room_ok(&store, &suite, &json!({"command": {"type": "select_recipient", "room_id": "room-1", "submission_id": sub_id, "recipient_id": "reviewer"}}));
    assert_eq!(sel["recipient_id"], "reviewer");

    let prep = room_ok(&store, &suite, &json!({"command": {"type": "prepare_execution", "room_id": "room-1", "submission_id": sub_id}}));
    assert_eq!(prep["ready"], true);

    let claimed = room_ok(&store, &suite, &json!({"command": {"type": "claim_execution", "room_id": "room-1", "submission_id": sub_id}}));
    assert_eq!(claimed["claimed"], true);

    let intent = room_ok(&store, &suite, &json!({"command": {"type": "execution_intent", "room_id": "room-1"}}));
    assert_eq!(intent["found"], true);

    let reconciled = room_ok(&store, &suite, &json!({"command": {"type": "reconcile_execution", "submission_id": sub_id, "status": "completed"}}));
    assert_eq!(reconciled["reconciled"], true);

    let sub2 = room_ok(&store, &suite, &json!({"command": {"type": "submit", "room_id": "room-1", "content": "Second"}}));
    let sub2_id = sub2["submission_id"].as_str().unwrap().to_string();
    let failed = room_ok(&store, &suite, &json!({"command": {"type": "fail_submission", "submission_id": sub2_id, "error": "boom"}}));
    assert_eq!(failed["failed"], true);

    let _ = room_ok(&store, &suite, &json!({"command": {"type": "submit", "room_id": "room-1", "content": "Third"}}));
    let cancelled = room_ok(&store, &suite, &json!({"command": {"type": "cancel_pending", "room_id": "room-1"}}));
    assert_eq!(cancelled["cancelled_count"], 1);

    // 3. Top-level commands
    let g = ok(&store, &suite, "upsert_permission_grant", &json!({"conversation_id": "c1", "grant": {"id": "g1", "tool": "bash"}}));
    assert_eq!(g["grants"].as_array().unwrap().len(), 1);

    let rg = ok(&store, &suite, "revoke_permission_grant", &json!({"conversation_id": "c1", "grant_id": "g1"}));
    assert_eq!(rg["revoked"], true);

    let imp = ok(&store, &suite, "import_conversation_transcript", &json!({"conversation_id": "c1", "messages": [{"role": "user", "content": "hi"}, {"role": "assistant", "content": "hello"}]}));
    assert_eq!(imp["imported_count"], 2);

    let hist = ok(&store, &suite, "query_canonical_history", &json!({"conversation_id": "c1"}));
    assert_eq!(hist["total"], 2);

    let adm = ok(&store, &suite, "admit_host_output", &json!({
            "arguments": {
                "routes": [{
                    "route": {
                        "kind": "native",
                        "adapter": "mlx",
                        "model_id": "fixture-native"
                    },
                    "max_output_tokens": 4096
                }],
                "preference": {"explicit": 2048}
            }
        }));
    assert_eq!(adm["resolved"]["source"], "explicit_preference");
    assert_eq!(adm["resolved"]["tokens"], 2048);

    let guid = ok(&store, &suite, "submit_task_guidance", &json!({"task_id": "t1", "guidance": "focus"}));
    assert_eq!(guid["ok"], true);
    let load_guid = ok(&store, &suite, "load_task_guidance_receipt", &json!({"task_id": "t1"}));
    assert_eq!(load_guid["found"], true);

    let cancel_owned = ok(&store, &suite, "request_owned_cancellation", &json!({"run_id": "run-1"}));
    assert_eq!(cancel_owned["cancelled"], true);

    let cur = ok(&store, &suite, "current_run", &json!({"conversation_id": "c1"}));
    assert_eq!(cur["active"], false);

    let ctx_usage = ok(&store, &suite, "local_run_context_usage", &json!({"conversation_id": "c1"}));
    assert_eq!(ctx_usage["conversation_id"], "c1");

    let sources = ok(&store, &suite, "read_conversation_tool_sources", &json!({"conversation_id": "c1"}));
    assert!(sources["mcp_servers"].is_array());

    let stg = ok(&store, &suite, "stage_archive_manifest", &json!({"entries": []}));
    assert_eq!(stg["staged"], true);

    let beg = ok(&store, &suite, "begin_archive_restore", &json!({}));
    let rid = beg["restore_id"].as_str().unwrap().to_string();
    let com = ok(&store, &suite, "commit_archive_restore", &json!({"restore_id": rid}));
    assert_eq!(com["status"], "committed");
    let rev = ok(&store, &suite, "archive_directory_revision", &json!({}));
    assert_eq!(rev, json!(2));

    // Canonical resolve_chat_model state machine & put_product_setting_checked CAS/validation
    let bad_default = ok(&store, &suite, "resolve_chat_model", &json!({"intent": {"kind": "inherit"}, "default_value_json": "{}", "candidates": []}));
    assert_eq!(bad_default, json!({"kind": "invalid_configuration"}));
    let explicit_overrides_bad = ok(&store, &suite, "resolve_chat_model", &json!({
            "intent": {"kind": "explicit", "profile_id": "api:valid"},
            "default_value_json": "{}",
            "candidates": [{"profile_id": "api:valid", "allowed_for_chat": true, "availability": "available"}]
        }));
    assert_eq!(
        explicit_overrides_bad,
        json!({"kind": "resolved", "profile_id": "api:valid", "origin": "conversation"})
    );
    let unavail = ok(&store, &suite, "resolve_chat_model", &json!({
            "intent": {"kind": "explicit", "profile_id": "api:restricted"},
            "candidates": [{"profile_id": "api:restricted", "allowed_for_chat": false, "availability": "available"}]
        }));
    assert_eq!(
        unavail,
        json!({"kind": "unavailable", "profile_id": "api:restricted", "origin": "conversation", "reason": "not_allowed_for_chat"})
    );
    assert!(dispatch_command(
        &store,
        &suite,
        "put_product_setting_checked",
        &json!({"key": "chat.default_model", "value_json": "{}", "updated_at_ms": 1}),
    )
    .is_err());
    let valid_profile = r#"{"version":1,"selection":{"kind":"profile","profile_id":"local:b"}}"#;
    let saved = ok(&store, &suite, "put_product_setting_checked", &json!({"key": "chat.default_model", "value_json": valid_profile, "updated_at_ms": 10}));
    assert_eq!(saved["revision"], 1);
    assert!(dispatch_command(
        &store,
        &suite,
        "put_product_setting_checked",
        &json!({"key": "chat.default_model", "value_json": valid_profile, "updated_at_ms": 11}),
    )
    .is_err());
    let valid_auto = r#"{"version":1,"selection":{"kind":"automatic"}}"#;
    let updated = ok(&store, &suite, "put_product_setting_checked", &json!({"key": "chat.default_model", "value_json": valid_auto, "expected_revision": 1, "updated_at_ms": 12}));
    assert_eq!(updated["revision"], 2);
    let no_cand = ok(&store, &suite, "resolve_chat_model", &json!({"intent": {"kind": "inherit"}, "default_value_json": valid_auto, "candidates": []}));
    assert_eq!(no_cand, json!({"kind": "no_automatic_candidate"}));

    let up = ok(&store, &suite, "begin_content_upload", &json!({"owner": {"conversation_id": "c1", "import_id": "imp1", "part_id": "p1"}, "expected_utf8_bytes": 5}));
    let uid = up["upload_id"].as_str().unwrap().to_string();
    let app_c = ok(&store, &suite, "append_content_chunk", &json!({"upload_id": uid, "owner": {"conversation_id": "c1", "import_id": "imp1", "part_id": "p1"}, "offset_bytes": 0, "text": "hello"}));
    assert_eq!(app_c["committed_utf8_bytes"], 5);
    let read_c = ok(&store, &suite, "read_content_upload_chunk", &json!({"upload_id": uid, "owner": {"conversation_id": "c1", "import_id": "imp1", "part_id": "p1"}, "offset_bytes": 0}));
    assert_eq!(read_c["text"], "hello");
    let seal = ok(&store, &suite, "seal_content_upload", &json!({"upload_id": uid, "owner": {"conversation_id": "c1", "import_id": "imp1", "part_id": "p1"}}));
    assert_eq!(seal["state"], "sealed");
    let prog = ok(&store, &suite, "content_upload_progress", &json!({"upload_id": uid, "owner": {"conversation_id": "c1", "import_id": "imp1", "part_id": "p1"}}));
    assert_eq!(prog["state"], "sealed");

    let rt = ok(&store, &suite, "runtime_task", &json!({"operation": "start", "task_id": "rt-1", "conversation_id": "c1"}));
    assert_eq!(rt["task"]["status"], "running");
    let rt_list = ok(&store, &suite, "runtime_task", &json!({"operation": "list", "conversation_id": "c1"}));
    assert_eq!(rt_list["tasks"].as_array().unwrap().len(), 1);
}

#[test]
fn daemon_real_sync_engine_branch_state_recovery_and_canonical_rpcs() {
    let TestAppEnv { dir, store, suite } = TestAppEnv::new();

    // 1. Real Sync Engine backed by Store sync_changes & sync_cursors
    store
        .record_sync_change(&SyncChangeRecord {
            id: "chg-local-1".into(),
            scope: "conv-sync".into(),
            entity_kind: "kv".into(),
            entity_id: "k1".into(),
            payload_json: r#"{"v":1}"#.into(),
            created_at_ms: 1000,
            resolved: false,
        })
        .unwrap();
    let pending = ok(&store, &suite, "pending_sync_changes", &json!({}));
    assert_eq!(pending.as_array().unwrap().len(), 1);
    assert_eq!(pending[0]["id"], "chg-local-1");

    let resolved = ok(&store, &suite, "resolve_sync_change", &json!({"id": "chg-local-1"}));
    assert_eq!(resolved, json!(true));
    let pending_after =
        ok(&store, &suite, "pending_sync_changes", &json!({}));
    assert!(pending_after.as_array().unwrap().is_empty());

    let saved_cur = ok(&store, &suite, "save_sync_cursor", &json!({"replica_id": "peer-a", "cursor": 42}));
    assert_eq!(saved_cur["cursor"], 42);
    let got_cur = ok(&store, &suite, "get_sync_cursor", &json!({"replica_id": "peer-a"}));
    assert_eq!(got_cur["cursor"], 42);

    // apply_remote_sync_page applies idempotently and updates cursor
    let page = json!({
        "input": {
            "replica_id": "peer-a",
            "next_cursor": 55,
            "changes": [
                {"id": "rem-1", "scope": "global", "entity_kind": "kv", "entity_id": "synced_key", "payload": {"hello": "world"}},
                {"id": "rem-2", "scope": "conv-rem", "entity_kind": "event", "entity_id": "ev-1", "payload": {"kind": "user_message", "payload": {"content": "from remote"}}}
            ]
        }
    });
    let r1 = ok(&store, &suite, "apply_remote_sync_page", &page);
    assert_eq!(r1["applied"], 2);
    assert_eq!(r1["skipped"], 0);
    assert_eq!(r1["cursor"], 55);
    assert_eq!(
        store.get_kv("synced_key").unwrap().unwrap()["hello"],
        "world"
    );

    // Re-applying same page MUST skip idempotently!
    let r2 = ok(&store, &suite, "apply_remote_sync_page", &page);
    assert_eq!(r2["applied"], 0);
    assert_eq!(r2["skipped"], 2);

    // 2. branch_conversation copies session_state and supports up_to_seq truncation
    let sess = Session {
        id: "conv-src".into(),
        title: "Original".into(),
        workspace_root: dir.path().display().to_string(),
        model_connection: None,
        model_id: None,
        created_at_ms: 1000,
        updated_at_ms: 1000,
    };
    store.upsert_session(&sess).unwrap();
    let e1 = store
        .append_event(
            "conv-src",
            "user_message",
            json!({"id": "u1", "role": "user", "content": "first"}),
            50_000,
        )
        .unwrap();
    let e2 = store
        .append_event(
            "conv-src",
            "assistant_message",
            json!({"id": "a1", "role": "assistant", "content": "second"}),
            50_000,
        )
        .unwrap();
    let _e3 = store
        .append_event(
            "conv-src",
            "user_message",
            json!({"id": "u2", "role": "user", "content": "third"}),
            50_000,
        )
        .unwrap();
    store
        .set_kv(
            "session_state:conv-src",
            &json!({
                "history": [
                    {"role": "user", "content": "first", "media": [{"filename": "notes.pdf"}]},
                    {"role": "assistant", "content": "", "tool_calls": [{"call_id": "c1"}]},
                    {"role": "tool", "call_id": "c1", "payload": {"text": "retained result"}},
                    {"role": "assistant", "content": "second"},
                    {"role": "user", "content": "third"}
                ],
                "pinned": true
            }),
        )
        .unwrap();

    let branched = ok(&store, &suite, "branch_conversation", &json!({"conversation_id": "conv-src", "up_to_seq": e2.seq}));
    let new_id = branched["conversation"]["id"].as_str().unwrap().to_string();
    let new_state = store
        .get_kv(&format!("session_state:{new_id}"))
        .unwrap()
        .unwrap();
    assert_eq!(new_state["pinned"], true);
    assert_eq!(new_state["history"].as_array().unwrap().len(), 4);
    assert_eq!(
        new_state["history"][2]["payload"]["text"],
        "retained result"
    );

    // truncate_conversation & prepare_edited_resend atomically trim session_state
    let _ = ok(&store, &suite, "prepare_edited_resend", &json!({"conversation_id": "conv-src", "from_seq": e2.seq}));
    let trimmed_state = store.get_kv("session_state:conv-src").unwrap().unwrap();
    assert_eq!(trimmed_state["history"].as_array().unwrap().len(), 1);
    assert_eq!(
        trimmed_state["history"][0]["media"][0]["filename"],
        "notes.pdf"
    );
    assert_eq!(e1.seq, 1);

    // A rewound or paged window must never expose a journal for a missing reply.
    store.set_kv("journal_heads_by_conv:conv-src", &json!([
        {"identity":{"conversation_id":"conv-src","assistant_message_id":"a1"}},
        {"identity":{"conversation_id":"conv-src","assistant_message_id":"failed:assistant"}}
    ])).unwrap();
    let failed = store
        .append_event(
            "conv-src",
            "run_error",
            json!({
                "run_id":"failed","status":"failed","error":"upstream unavailable"
            }),
            50_000,
        )
        .unwrap();
    let projection_scope = Store::conversation_projection_scope("conv-src");
    for _ in 0..10 {
        store
            .append_event(&projection_scope, "projection", json!({}), 100)
            .unwrap();
    }
    let window = ok(&store, &suite, "load_conversation_projection_window_v1", &json!({"conversation_id":"conv-src","limit":1}));
    assert_eq!(
        window["assistant_journal_heads"].as_array().unwrap().len(),
        1
    );
    let reply = &window["projection"]["messages"][0];
    assert_eq!(reply["message_id"], "failed:assistant");
    assert_eq!(reply["state"], "failed");
    assert_eq!(reply["parts"][0]["kind"], "error");
    assert_eq!(reply["parts"][0]["message"], "upstream unavailable");
    store.truncate_events_from("conv-src", failed.seq).unwrap();
    let updated = ok(&store, &suite, "load_conversation_projection_window_update_v1", &json!({"conversation_id":"conv-src","after_sequence":window["event_sequence"],"limit":1}));
    assert!(
        updated["event_sequence"].as_u64().unwrap() > window["event_sequence"].as_u64().unwrap()
    );
    assert!(updated["assistant_journal_heads"]
        .as_array()
        .unwrap()
        .is_empty());

    // 3. Active run tracking, durable permission_grant projection, & recovery inspection
    store
        .put_module_record(
            "permission_grant",
            "pg-1",
            &json!({"id": "pg-1", "session_id": "conv-src", "tool": "bash", "active": true}),
        )
        .unwrap();
    let perm_proj = ok(&store, &suite, "load_conversation_permission_projection_v1", &json!({"conversation_id": "conv-src"}));
    assert_eq!(perm_proj["grants"].as_array().unwrap().len(), 1);
    assert_eq!(perm_proj["grants"][0]["id"], "pg-1");

    store
        .put_module_record(
            "durable_task",
            "dt-1",
            &json!({"task_id": "dt-1", "session_id": "conv-src", "status": "interrupted", "role": "worker"}),
        )
        .unwrap();
    store
        .set_kv(
            "turn_verification:conv-src",
            &json!({
                "all_modified_verified": false,
                "modified_files": [{"uri": "file:///tmp/a.rs", "operation": "write", "last_modified_step": 1, "verified_after_edit": false}]
            }),
        )
        .unwrap();
    let rec_run = ok(&store, &suite, "inspect_run_recovery", &json!({"conversation_id": "conv-src"}));
    assert_eq!(rec_run["recoverable"], true);
    assert_eq!(rec_run["state"], "interrupted");

    let rec_eff = ok(&store, &suite, "inspect_unknown_effect_recovery", &json!({"conversation_id": "conv-src"}));
    assert_eq!(rec_eff["pending"], true);

    let rec_owned = ok(&store, &suite, "inspect_owned_task_recovery", &json!({"conversation_id": "conv-src"}));
    assert_eq!(rec_owned["pending"], true);

    // 4. Direct event range / FTS historical reads
    let hist_part = ok(&store, &suite, "read_historical_part", &json!({"conversation_id": "conv-src", "seq": 1}));
    assert_eq!(hist_part["found"], true);
    assert_eq!(hist_part["content"], "first");

    let range_fts = ok(&store, &suite, "read_conversation_text_range", &json!({"conversation_id": "conv-src", "query": "first"}));
    assert!(range_fts["text"].as_str().unwrap().contains("first"));

    // 5. Missing canonical & resource RPCs
    let pdf = ok(&store, &suite, "put_conversation_pdf_resource", &json!({"conversation_id": "conv-src", "resource_id": "pdf-1", "filename": "spec.pdf", "data_base64": "JVBERi0=", "page_count": 3}));
    assert_eq!(pdf["resource_id"], "pdf-1");
    let pdf_read = ok(&store, &suite, "read_conversation_resource", &json!({"conversation_id": "conv-src", "resource_id": "pdf-1"}));
    assert_eq!(pdf_read["resource"]["filename"], "spec.pdf");
    let pdf_list = ok(&store, &suite, "list_conversation_resources", &json!({"conversation_id": "conv-src"}));
    assert_eq!(pdf_list["resources"].as_array().unwrap().len(), 1);
    let pdf_del = ok(&store, &suite, "delete_conversation_resource", &json!({"conversation_id": "conv-src", "resource_id": "pdf-1"}));
    assert_eq!(pdf_del["deleted"], true);

    let adm = ok(&store, &suite, "admit_conversation_user_message", &json!({"input": {"conversation_id": "conv-src", "message_id": "m-admit-1", "content": "queued hello"}}));
    assert_eq!(adm["admitted"], true);

    let begun = ok(&store, &suite, "begin_queued_user_turn", &json!({"input": {"conversation_id": "conv-src", "command_id": "run-q-1", "core_config": {"model": "gpt-4o"}}}));
    assert_eq!(begun["run_id"], "run-q-1");
    let active = ok(&store, &suite, "active_run", &json!({"conversation_id": "conv-src"}));
    assert_eq!(active["active"], true);
    assert_eq!(active["run_id"], "run-q-1");

    let exact = ok(&store, &suite, "load_exact_run_invocation", &json!({"conversation_id": "conv-src", "expected_run_id": "run-q-1", "assistant_message_id": "run-q-1:assistant"}));
    assert_eq!(exact["run_id"], "run-q-1");
    assert_eq!(
        exact["invocation_config_digest"].as_str().unwrap().len(),
        64
    );

    let staged = ok(&store, &suite, "stage_assistant_journal_content", &json!({
            "input": {
                "record": {"identity": {"conversation_id": "conv-src", "run_id": "run-q-1", "assistant_message_id": "run-q-1:assistant"}},
                "part_id": "part-1",
                "content": {"content_id": "c-1"},
                "chunks": [{"text": "Hello journal world"}]
            }
        }));
    assert_eq!(staged["staged"], true);

    let j_parts = ok(&store, &suite, "read_assistant_journal_parts", &json!({"snapshot": {"identity": {"conversation_id": "conv-src", "run_id": "run-q-1"}, "at": {"revision": "1"}}}));
    assert_eq!(j_parts["parts"].as_array().unwrap().len(), 1);

    let j_changes = ok(&store, &suite, "read_assistant_journal_part_changes", &json!({"snapshot": {"identity": {"conversation_id": "conv-src", "run_id": "run-q-1"}, "at": {"revision": "1"}}, "base": {"revision": "0"}}));
    assert_eq!(j_changes["changes"].as_array().unwrap().len(), 1);

    let j_range = ok(&store, &suite, "read_assistant_journal_range", &json!({"snapshot": {"identity": {"conversation_id": "conv-src", "run_id": "run-q-1"}}, "part_id": "part-1", "content": {"content_id": "c-1"}, "offset_bytes": "6", "limit_bytes": 7}));
    assert_eq!(j_range["text"], "journal");
    assert_eq!(j_range["end_of_content"], false);

    clear_active_run(&store, "conv-src");
}

#[test]
fn daemon_expert_room_fixes_and_mobile_delegated_task_lifecycle() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    // 1. Expert description preservation + explicit model_override clear + delete_agent alias with nested input
    let exp = room_ok(&store, &suite, &json!({
            "command": {
                "type": "configure_agent",
                "input": {
                    "id": "exp-1",
                    "name": "Reviewer",
                    "role": "reviewer",
                    "description": "Careful Rust code reviewer",
                    "model_override": "gpt-5"
                }
            }
        }));
    assert_eq!(exp["expert"]["description"], "Careful Rust code reviewer");
    assert_eq!(exp["expert"]["model_override"], "gpt-5");

    let cleared = room_ok(&store, &suite, &json!({
            "command": {
                "type": "configure_agent",
                "input": {
                    "id": "exp-1",
                    "model_override": null
                }
            }
        }));
    assert_eq!(
        cleared["expert"]["description"],
        "Careful Rust code reviewer"
    );
    assert!(cleared["expert"]["model_override"].is_null());

    let del_agent = room_ok(&store, &suite, &json!({
            "command": {
                "type": "delete_agent",
                "input": {"id": "exp-1", "expert_id": "exp-1"}
            }
        }));
    assert_eq!(del_agent["deleted"], true);

    // 2. Room session_id attach + detach/null clear + delete_room with nested input
    let _ = room_ok(&store, &suite, &json!({"command": {"type": "create_room", "input": {"id": "rm-2", "name": "Ops"}}}));
    let attached = room_ok(&store, &suite, &json!({"command": {"type": "update_room", "input": {"id": "rm-2", "conversation_id": "conv-attach-1"}}}));
    assert_eq!(attached["room"]["session_id"], "conv-attach-1");
    let detached = room_ok(&store, &suite, &json!({"command": {"type": "update_room", "input": {"id": "rm-2", "detach": true}}}));
    assert_eq!(detached["room"]["session_id"], "");
    let attached2 = room_ok(&store, &suite, &json!({"command": {"type": "update_room", "input": {"id": "rm-2", "session_id": "conv-attach-2"}}}));
    assert_eq!(attached2["room"]["session_id"], "conv-attach-2");
    let cleared_null = room_ok(&store, &suite, &json!({"command": {"type": "update_room", "input": {"id": "rm-2", "session_id": null}}}));
    assert_eq!(cleared_null["room"]["session_id"], "");
    let del_room = room_ok(&store, &suite, &json!({"command": {"type": "delete_room", "input": {"id": "rm-2", "room_id": "rm-2"}}}));
    assert_eq!(del_room["deleted"], true);

    // 3. All 6 mobile delegated task commands
    let captured = ok(&store, &suite, "capture_mobile_delegation_configuration", &json!({
            "config": {
                "session_id": "parent-sess-1",
                "tools": [{"function": {"name": "read_file"}}],
                "host_catalog": {"host_id": "ios-host-1"},
                "context_window": {"context_window_tokens": 128000, "reserved_output_tokens": 4096},
                "turn_identity": {
                    "host_invocation": {"primary": {}, "generation": {}, "output_admission": {}},
                    "host_dependencies": {},
                    "model_capability": {}
                }
            },
            "settings": {"project_root": "ios-device"}
        }));
    assert_eq!(
        captured["turn_identity"]["delegation"]["project_root"],
        "ios-device"
    );

    let prepared = ok(&store, &suite, "prepare_mobile_delegated_task", &json!({
            "input": {
                "request": {
                    "conversation_id": "parent-sess-1",
                    "payload": {
                        "call_id": "call-spawn-1",
                        "capability_id": "spawn_agent",
                        "input": {"prompt": "Inspect logs", "title": "Log Inspector"}
                    }
                },
                "now_ms": 1000
            }
        }));
    let task_id = prepared["prepared"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(prepared["response"]["type"], "task_promoted");
    assert_eq!(
        prepared["prepared"]["task"]["owner_session_id"],
        "parent-sess-1"
    );

    let child_cfg = ok(&store, &suite, "load_mobile_task_child_configuration", &json!({"task_id": task_id}));
    assert_eq!(
        child_cfg["session_id"],
        prepared["prepared"]["task"]["child_session_id"]
    );
    assert_eq!(child_cfg["host_catalog"]["host_id"], "ios-host-1");

    let admitted = ok(&store, &suite, "admit_mobile_task_child", &json!({
            "input": {
                "task_id": task_id,
                "parent_conversation_id": "parent-sess-1",
                "worker": {"pid": 42},
                "now_ms": 2000,
                "lease_until_ms": 62000,
                "candidate_config": child_cfg,
                "current_tools": []
            }
        }));
    assert_eq!(admitted["task_id"], task_id);
    assert_eq!(admitted["attempt"], 1);
    assert_eq!(admitted["cancellation_only"], false);
    assert_eq!(
        admitted["invocation"]["core_session_id"],
        child_cfg["session_id"]
    );

    let guided = ok(&store, &suite, "prepare_mobile_task_guidance", &json!({
            "input": {
                "request": {
                    "payload": {
                        "call_id": "call-guide-1",
                        "input": {"task_id": task_id, "message": "Check stderr too"}
                    }
                },
                "now_ms": 2500
            }
        }));
    assert_eq!(guided["type"], "tool_completed");
    assert_eq!(guided["outcome"], "succeeded");

    let observed = ok(&store, &suite, "observe_mobile_task", &json!({
            "input": {
                "request": {
                    "payload": {
                        "call_id": "call-obs-1",
                        "capability_id": "wait_task",
                        "input": {"task_id": task_id, "wait_ms": 3000}
                    }
                },
                "now_ms": 3000
            }
        }));
    assert_eq!(observed["terminal"], false);
    assert_eq!(observed["wait_ms"], 3000);
    assert_eq!(observed["response"]["type"], "tool_completed");
}

#[test]
fn daemon_v2_cross_platform_canonical_contracts_hold() {
    let dir = std::env::temp_dir().join(format!("nola-v2-contracts-{}", new_id()));
    let _ = std::fs::create_dir_all(&dir);
    let db = dir.join("nola.db");
    let store = Store::open(&db).unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.clone(), Some(dir.clone()));

    // 1. Conversation creation, case-insensitive lookup, load_conversation vs projection_v1 parts, UTF-8 export slicing
    let conv_id = "11111111-2222-3333-4444-555555555555";
    let _ = ok(&store, &suite, "create_conversation", &json!({"id": conv_id, "title": "V2 Contracts"}));
    let utf8_text = "你好世界🌍".repeat(20);
    let _ = ok(&store, &suite, "import_conversation_transcript", &json!({
            "conversation_id": conv_id,
            "messages": [{"id": "m-1", "role": "user", "parts": [{"id": "p-1", "kind": "text", "content_text": utf8_text}]}]
        }));
    let loaded = ok(&store, &suite, "load_conversation", &json!({"conversation_id": conv_id.to_uppercase()}));
    assert_eq!(loaded["messages"][0]["id"], "m-1");
    assert!(loaded["messages"][0]["parts"][0].get("id").is_some());
    let proj = ok(&store, &suite, "load_conversation_projection_v1", &json!({"conversation_id": conv_id}));
    let p0 = proj["messages"][0]["parts"][0].as_object().unwrap();
    assert_eq!(p0.len(), 5);
    assert!(p0.contains_key("part_id") && p0.contains_key("markdown") && !p0.contains_key("id"));

    let page = ok(&store, &suite, "load_conversation_export_page", &json!({"conversation_id": conv_id}));
    assert_eq!(page["conversation"]["id"], conv_id);
    let range = ok(&store, &suite, "read_conversation_export_range", &json!({"conversation_id": conv_id, "message_id": "m-1", "part_id": "p-1", "field": "content_text", "offset_bytes": 0, "limit_bytes": 10}));
    assert_eq!(range["end_of_content"], false);
    assert!(range["text"].as_str().unwrap().len() <= 10);

    // 2. Capabilities + strict core_config validation + strict 2-key load_run_identity + permission projection control owner
    let ui_cap = ok(&store, &suite, "read_ui_capability", &json!({}));
    assert_eq!(ui_cap["descriptor"]["id"], "render_ui");
    let peer_cap = ok(&store, &suite, "read_expert_exchange_capability", &json!({}));
    assert_eq!(peer_cap["tool"]["function"]["name"], "delegate_expert");
    assert!(dispatch_command(
        &store,
        &suite,
        "begin_assistant_turn",
        &json!({"input": {"conversation_id": conv_id, "core_config": {"host_id": "bad"}, "submission": {"type": "user_input"}}}),
    )
    .is_err());
    let begun = ok(&store, &suite, "begin_assistant_turn", &json!({"input": {"conversation_id": conv_id, "core_config": {"session_id": "s1", "model": "m1"}, "submission": {"type": "user_input", "submission_id": "run-1"}}}));
    assert_eq!(begun["execution"]["control"]["session_id"], "s1");
    let ident = ok(&store, &suite, "load_run_identity", &json!({"run_id": "run-1"}));
    assert_eq!(ident.as_object().unwrap().len(), 2);
    assert_eq!(ident["run_id"], "run-1");
    let perm = ok(&store, &suite, "load_conversation_permission_projection_v1", &json!({"conversation_id": conv_id, "run_id": "run-1"}));
    assert_eq!(perm["session_id"], "s1");
    assert_eq!(perm["permissions"]["revision"], 1);

    // 3. In-place resend idempotency, fabricated compaction lineage rejection, compaction tight window rejection
    let resend = ok(&store, &suite, "prepare_in_place_resend", &json!({"input": {"operation_id": "op-1", "conversation_id": conv_id, "message_id": "m-1", "edited_text": "edited"}}));
    assert_eq!(resend["run_id"], "op-1");
    assert!(resend.get("conversation_id").is_none());
    assert!(dispatch_command(
        &store,
        &suite,
        "context",
        &json!({"command": {"type": "commit_maintenance", "input": {"source": {"conversation_id": conv_id}, "summary": "bad", "original_input": {"messages": [{"id": "fabricated-id"}]}}}}),
    )
    .is_err());
    assert!(dispatch_command(
        &store,
        &suite,
        "step_compaction_summary",
        &json!({"step": {"type": "start", "messages": [{"role": "user", "content": "hi"}], "context_window_tokens": 8000, "output_tokens": 4096, "target_tokens": 1024}}),
    )
    .is_err());

    // 4. Skill sync idempotency, hidden visibility CAS, tombstone non-resurrection
    let sync_in = json!({"command": {"type": "synchronize_built_ins", "inputs": [{"id": "s-bi", "source": "built_in", "display_name": "BuiltIn", "summary": "sum", "category": "general", "instructions_ref": "builtin://x", "instructions_text": "body", "required_tools": [], "default_mode": "inline", "version": "1.0.0"}]}});
    let s1 = ok(&store, &suite, "skill", &sync_in);
    let s2 = ok(&store, &suite, "skill", &sync_in);
    assert_eq!(s1[0]["revision"], 1);
    assert_eq!(s2[0]["revision"], 1);
    let removed = ok(&store, &suite, "skill", &json!({"command": {"type": "remove_built_in", "id": "s-bi", "expected_revision": 1}}));
    assert_eq!(removed["record"]["enabled"], false);
    assert!(dispatch_command(
        &store,
        &suite,
        "skill",
        &json!({"command": {"type": "restore_built_ins", "expected_revisions": {"s-bi": 2}}}),
    )
    .is_err());

    // 5. Memory snapshot conflict & read-back parity + auxiliary observe_source receipt unwrap
    let m1 = ok(&store, &suite, "memory", &json!({"command": {"type": "replace", "expected": [], "candidates": [{"record": {"id": "mem-1", "content": "alpha", "kind": "preference"}}]}}));
    let m_list = ok(&store, &suite, "memory", &json!({"command": {"type": "list"}}));
    assert_eq!(m1[0]["created_at_ms"], m_list["items"][0]["created_at_ms"]);
    assert!(dispatch_command(
        &store,
        &suite,
        "memory",
        &json!({"command": {"type": "replace", "expected": [], "candidates": []}}),
    )
    .is_err());

    let obs = ok(&store, &suite, "auxiliary_invocation", &json!({"command": {"type": "observe_source", "local_owner": {"kind": "account", "account_id": "a1"}, "observation": {"source_host_id": "h1", "operation_id": "op1", "attempt_id": "op1:physical", "receipt": {"operation": {"id": "op1", "scenario": "event_summary", "state": "running", "revision": 2, "attempts_started": 1}, "attempt": {"id": "op1:physical", "state": "running", "revision": 1}, "dispatch_permitted": false}}}}));
    assert_eq!(obs["attempt"]["id"], "op1:physical");
    let slot = ok(&store, &suite, "load_auxiliary_source_slot", &json!({"local_owner": {"kind": "account", "account_id": "a1"}, "scenario": "event_summary"}));
    assert_eq!(slot["attempt_id"], "op1:physical");

    // 6. Compaction prepare_maintenance cannot_fit on tight 8K/4K window, expert preview_capture rejection & load_manifest(message_id),
    //    and permission request consumption + resource-scoped allow_conversation grant reuse vs different-file re-prompt.
    let tight_plan = ok(&store, &suite, "context", &json!({"command": {"type": "prepare_maintenance", "source": {"conversation_id": conv_id}, "input": {"mode": "force_summary", "messages": [{"id": "m-1", "role": "user", "content": "a"}, {"id": "m-2", "role": "assistant", "content": "b"}, {"id": "m-3", "role": "user", "content": "c"}], "budget": {"context_window_tokens": 8000, "reserved_output_tokens": 4096, "keep_recent_messages": 1}}}}));
    assert_eq!(tight_plan["output"]["action"], "cannot_fit");

    let preview_err = dispatch_command(
        &store,
        &suite,
        "native_expert_host_operation",
        &json!({"operation": {"kind": "preview_capture", "input": {"conversation_id": conv_id}}}),
    )
    .unwrap_err();
    assert_eq!(preview_err.0, "requires_main_agent_turn");
    let missing_manifest = ok(&store, &suite, "native_expert_host_operation", &json!({"operation": {"kind": "load_manifest", "conversation_id": conv_id, "message_id": "m-1"}}));
    assert!(missing_manifest.is_null());

    let perm_begun = ok(&store, &suite, "begin_assistant_turn", &json!({"input": {"conversation_id": conv_id, "core_config": {"session_id": "s-perm", "model": "m1", "host_catalog": {"capabilities": {"device_read_file": {"permission_domain": "files_read"}}}}, "submission": {"type": "user_input", "submission_id": "run-perm"}}}));
    assert_eq!(perm_begun["execution"]["control"]["session_id"], "s-perm");
    let reqs0 = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-perm"}}));
    let m0_id = reqs0["requests"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-perm", "response": {"request_id": m0_id, "sequence": 2, "payload": {"type": "model_completed", "items": [], "tool_calls": [{"call_id": "c1", "name": "device_read_file", "arguments": {"uri": "file:///a.txt"}}]}}}}));
    let reqs1 = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-perm"}}));
    assert_eq!(reqs1["requests"].as_array().unwrap().len(), 1);
    assert_eq!(
        reqs1["requests"][0]["payload"]["type"],
        "request_permission"
    );
    let perm_id = reqs1["requests"][0]["payload"]["permission_request_id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(&store, &suite, "reduce_and_commit_active_submission", &json!({"input": {"run_id": "run-perm", "submission": {"type": "permission_response", "request_id": perm_id, "decision": "allow_conversation", "grant": {"scope": "conversation"}}}}));
    let reqs2 = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-perm"}}));
    assert_eq!(reqs2["requests"].as_array().unwrap().len(), 1);
    assert_eq!(reqs2["requests"][0]["payload"]["type"], "execute_tool");
    let t1_id = reqs2["requests"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-perm", "response": {"request_id": t1_id, "sequence": 3, "payload": {"type": "tool_completed", "call_id": "c1", "output":{"contract":"nola.tool_result.v1","data":{"receipt":"first-call-result"}}}}}}));
    let reqs3 = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-perm"}}));
    let m1_id = reqs3["requests"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    // Same URI reuses conversation grant without re-prompting; different URI must ask permission again.
    ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-perm", "response": {"request_id": m1_id, "sequence": 4, "payload": {"type": "model_completed", "items": [], "tool_calls": [{"call_id": "c2", "name": "device_read_file", "arguments": {"uri": "file:///a.txt"}}, {"call_id": "c3", "name": "device_read_file", "arguments": {"uri": "file:///b.txt"}}]}}}}));
    let reqs4 = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-perm"}}));
    let types: Vec<&str> = reqs4["requests"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r.pointer("/payload/type").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(types, vec!["execute_tool", "request_permission"]);

    // Handle a mixed batch in reverse order. Only one continuation may be
    // dispatched, retaining the prior tool round and the real per-call outcomes.
    let denied = &reqs4["requests"][1];
    ok(&store, &suite, "reduce_and_commit_active_submission", &json!({"input":{"run_id":"run-perm","submission":{"type":"permission_response",
            "request_id":denied["payload"]["permission_request_id"],"decision":"deny"}}}));
    let snapshot = store.get_kv("committed_run:run-perm").unwrap().unwrap();
    assert_eq!(
        snapshot["requests"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|r| r["payload"]["type"] == "model_stream")
            .count(),
        2
    );
    let failed = json!({"input":{"conversation_id":conv_id,"run_id":"run-perm","response":{
        "request_id":reqs4["requests"][0]["request_id"],"payload":{
            "type":"tool_completed","call_id":"c2","outcome":"failed",
            "output":{"contract":"nola.tool_result.v1","data":{"error":"test_read_failed"}}}}}});
    for _ in 0..2 {
        ok(&store, &suite, "reduce_and_accept_host_response", &failed);
    }
    let snapshot = store.get_kv("committed_run:run-perm").unwrap().unwrap();
    let models: Vec<_> = snapshot["requests"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["payload"]["type"] == "model_stream")
        .collect();
    assert_eq!(models.len(), 3);
    let items = models[2]["payload"]["messages"].as_array().unwrap();
    let ids: Vec<_> = items.iter().filter_map(|i| i["call_id"].as_str()).collect();
    assert_eq!(ids, ["c1", "c1", "c2", "c3", "c2", "c3"]);
    assert!(items
        .iter()
        .any(|i| i["output"]["receipt"] == "first-call-result"));
    assert!(items.iter().any(|i| i["call_id"] == "c2"
        && i["output"]["error"] == "test_read_failed"
        && i["is_error"] == true));
    assert!(items.iter().any(|i| i["call_id"] == "c3"
        && i["output"]["error"] == "permission_denied"
        && i["is_error"] == true));

    // 7. Assistant journal publication, snapshot/parts/range reader, message admissions, terminal seal, and expired lease recovery.
    let j_sub_id = json!({
        "source_host_id": "h-j", "client_id": "c-j", "conversation_id": conv_id,
        "submission_id": "run-j", "user_message_id": "u-j", "assistant_message_id": "a-j"
    });
    let reg = ok(&store, &suite, "register_source_submission", &json!({"identity": j_sub_id, "request": {"conversationId": conv_id}}));
    assert_eq!(reg["created"], true);
    let _ = ok(&store, &suite, "begin_assistant_turn", &json!({"input": {"conversation_id": conv_id, "user_message_id": "u-j", "assistant_message_id": "a-j", "user_text": "hello", "core_config": {"session_id": "s-j", "model": "m1", "turn_identity": {"host_dependencies":[]}, "permission_rules": {"rules": [{"capability_id": "fixture_read", "decision": "ask"}]}}, "submission": {"type": "user_input", "submission_id": "run-j"}}}));
    let adm_head = ok(&store, &suite, "local_run_message_admission_head", &json!({"conversation_id": conv_id, "run_id": "run-j"}));
    assert_eq!(adm_head["sequence"], "1");
    let rec_state = ok(&store, &suite, "run_message_admission_reception_state", &json!({"source_host_id": "h-j", "through": adm_head}));
    let adm_page = ok(&store, &suite, "read_run_message_admissions", &json!({"after": rec_state, "through": adm_head}));
    assert_eq!(adm_page["complete"], true);
    let _ = ok(&store, &suite, "receive_run_message_admissions", &json!({"source_host_id": "h-j", "page": adm_page}));
    // Model emits reasoning delta, then rule-gated permission, then after lease expiry recovers with fresh delivery, resolves permission, completes tool & answer, and seals.
    let j_reqs0 = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-j", "worker_generation": "g1", "lease_owner": "o1", "claimed_at_ms": 1000, "lease_expires_at_ms": 2000}}));
    let jm0_id = j_reqs0["requests"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(j_reqs0["requests"][0]["attempt_started"], false);
    let _ = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-j", "response": {"request_id": jm0_id, "payload": {"type": "model_attempt_started", "provider": "local", "model": "m1", "reason": "initial"}}}}));
    let j_reqs0_again = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-j", "worker_generation": "g1", "lease_owner": "o1", "claimed_at_ms": 1005, "lease_expires_at_ms": 2005}}));
    assert_eq!(j_reqs0_again["requests"][0], j_reqs0["requests"][0]);
    let jm0_r_pid = j_reqs0["requests"][0]["payload"]["reasoning_part_id"]
        .as_str()
        .unwrap()
        .to_string();
    let jm0_t_pid = j_reqs0["requests"][0]["payload"]["text_part_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-j", "response": {"request_id": jm0_id, "payload": {"type": "model_delta", "channel": "reasoning", "part_id": jm0_r_pid, "delta": "thinking"}}}}));
    let perm_tr = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-j", "response": {"request_id": jm0_id, "payload": {"type": "model_completed", "items": [], "tool_calls": [{"call_id": "jc1", "name": "fixture_read", "arguments": {}}]}}}}));
    assert_eq!(perm_tr["control"]["turn_status"], "awaiting_permission");
    let awaiting_proj = ok(&store, &suite, "load_conversation_projection_v1", &json!({"conversation_id": conv_id}));
    assert_eq!(
        awaiting_proj["active_run"]["state"],
        "waiting_for_permission"
    );
    assert!(awaiting_proj["messages"]
        .as_array()
        .unwrap()
        .iter()
        .any(|m| m["message_id"] == "a-j" && m["state"] == "running"));
    let messages = awaiting_proj["messages"].as_array().unwrap();
    for offset in 0..=messages.len() {
        let page = ok(&store, &suite, "load_conversation_projection_page_v1", &json!({"conversation_id":conv_id,"offset":offset,"limit":1}));
        let expected = messages.get(offset).into_iter().collect::<Vec<_>>();
        assert_eq!(page["messages"].as_array().unwrap().iter().collect::<Vec<_>>(), expected);
    }
    let j_preqs = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-j", "worker_generation": "g1", "lease_owner": "o1", "claimed_at_ms": 1000, "lease_expires_at_ms": 2000}}));
    assert_eq!(
        j_preqs["requests"][0]["payload"]["type"],
        "request_permission"
    );
    assert_eq!(
        j_preqs["requests"][0]["payload"]["allow_conversation"],
        true
    );
    let inspected_perm = ok(&store, &suite, "inspect_mobile_permission_request", &json!({"request": j_preqs["requests"][0], "now_ms": 1500}));
    assert_eq!(inspected_perm["conversation_id"], conv_id);
    assert_eq!(inspected_perm["run_id"], "run-j");
    assert_eq!(inspected_perm["payload"], j_preqs["requests"][0]["payload"]);
    let exact_j = ok(&store, &suite, "load_exact_run_invocation", &json!({"conversation_id": conv_id, "expected_run_id": "run-j", "assistant_message_id": "a-j"}));
    assert!(exact_j.get("recovery_context").is_none());
    let recovery = ok(&store, &suite, "load_exact_run_invocation", &json!({
        "conversation_id": conv_id, "expected_run_id": "run-j",
        "assistant_message_id": "a-j", "include_recovery_context": true
    }));
    assert_eq!(recovery["recovery_context"], json!({"input_origin":"interactive_user","host_dependencies":[]}));
    let mut stale = j_preqs["requests"][0].clone();
    stale["payload"]["capability_id"] = json!("different");
    assert!(dispatch_command(&store, &suite, "inspect_mobile_permission_request", &json!({"request":stale})).is_err());
    let auth_receipt = ok(&store, &suite, "validate_mobile_run_recovery_authority", &json!({
            "conversation_id": conv_id,
            "expected_run_id": "run-j",
            "assistant_message_id": "a-j",
            "expected_invocation_config_digest": exact_j["invocation_config_digest"]
        }));
    assert_eq!(auth_receipt.as_object().unwrap().len(), 4);
    assert_eq!(auth_receipt["run_id"], "run-j");
    let perm_proj_j = ok(&store, &suite, "load_conversation_permission_projection_v1", &json!({"conversation_id": conv_id, "run_id": "run-j"}));
    let pend0 = &perm_proj_j["permissions"]["pending"][0];
    assert_eq!(pend0["allow_conversation"], true);
    assert!(
        pend0["permission_domain"].is_string()
            && pend0["rationale"].is_string()
            && pend0["evaluation"].is_object()
    );
    let sched = ok(&store, &suite, "load_runtime_effect_work_schedule", &json!({"input": {"conversation_ids": [conv_id], "now_ms": 3000}}));
    assert_eq!(sched["runs"][0]["reason"], "recover_expired_lease");
    let exec_st = ok(&store, &suite, "load_host_execution_state", &json!({"conversation_id": conv_id}));
    assert!(exec_st["control"]["revision"].as_u64().unwrap() >= 1);
    assert_eq!(exec_st["control"]["turn_status"], "awaiting_permission");
    let recov = ok(&store, &suite, "recover_expired_run_deliveries", &json!({"conversation_id": conv_id, "expected_run_id": "run-j", "interrupted_at_ms": 3000}));
    assert_eq!(recov["recovered_count"], 1);
    let j_preqs2 = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-j", "worker_generation": "g2", "lease_owner": "o2", "claimed_at_ms": 3001, "lease_expires_at_ms": 5000}}));
    let jp_req_id = j_preqs2["requests"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let jp_perm_id = j_preqs2["requests"][0]["payload"]["permission_request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-j", "response": {"request_id": jp_req_id, "payload": {"type": "permission_resolved", "request_id": jp_perm_id, "resolution": {"decision": "allow_once"}}}}}));
    let jt_reqs = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-j"}}));
    assert_eq!(
        jt_reqs["requests"][0]["payload"]["permission_profile"],
        "workspace_auto"
    );
    let jt_id = jt_reqs["requests"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-j", "response": {"request_id": jt_id, "payload": {"type": "tool_completed", "call_id": "jc1", "output": {"text": "ok"}, "artifacts": []}}}}));
    let jm1_reqs = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-j"}}));
    let jm1_id = jm1_reqs["requests"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let _ = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-j", "response": {"request_id": jm1_id, "payload": {"type": "model_committed_delta", "part_id": jm0_t_pid, "delta": "Final answer"}}}}));
    let term_tr = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-j", "response": {"request_id": jm1_id, "payload": {"type": "model_completed", "items": [{"type": "message", "id": jm0_t_pid, "role": "assistant", "content": "Final answer"}], "tool_calls": []}}}}));
    assert_eq!(term_tr["control"]["turn_status"], "completed");
    let j_heads = ok(&store, &suite, "local_run_assistant_journal_heads", &json!({"conversation_id": conv_id, "run_id": "run-j", "limit": 64}));
    let snap = ok(&store, &suite, "open_assistant_journal_snapshot", &json!({"at": j_heads[0]}));
    let j_parts = ok(&store, &suite, "read_assistant_journal_parts", &json!({"snapshot": snap, "max_records": 64}));
    assert!(j_parts["parts"].as_array().unwrap().len() >= 3);
    let text_part = j_parts["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["metadata"]["kind"] == "text")
        .unwrap();
    let j_range = ok(&store, &suite, "read_assistant_journal_range", &json!({"snapshot": snap, "part_id": text_part["part_id"], "content": text_part["bodies"][0], "offset_bytes": "0", "limit_bytes": 1024}));
    assert_eq!(j_range["text"], "Final answer");
    let seal = ok(&store, &suite, "local_assistant_run_terminal_seal", &json!({"conversation_id": conv_id, "run_id": "run-j"}));
    assert_eq!(seal["protocol_version"], 1);
    assert_eq!(seal["result"]["value"]["kind"], "answered");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn daemon_p0_p1_macos_ios_android_contracts_work() {
    let store = Store::open_in_memory().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    // Create conversation
    let conv_id = "conv-contract-1";
    let _ = ok(&store, &suite, "create_conversation", &json!({"conversation_id": conv_id, "title": "Initial"}));

    // 2a. list_open_user_input_waits returns top-level JSON array
    let waits = ok(&store, &suite, "list_open_user_input_waits", &json!({"conversation_id": conv_id}));
    assert!(waits.is_array());

    // 2c. count_checkpoints returns top-level integer
    let cp_count = ok(&store, &suite, "context", &json!({"command": {"type": "count_checkpoints", "conversation_id": conv_id}}));
    assert_eq!(cp_count, json!(0));

    // 2b. projection_snapshot (conversation + conversations), projection_cursor_wait, projection_event_suffix
    let snap = ok(&store, &suite, "projection_snapshot", &json!({
            "scope": {"type": "conversation", "conversation_id": conv_id},
            "page": {"offset": 0, "limit": 64}
        }));
    assert_eq!(snap["records"][0]["entity_type"], "conversation_projection");
    assert_eq!(snap["records"][0]["entity_id"], conv_id);
    assert_eq!(snap["page"]["has_more"], false);
    let init_seq = snap["cursor"]["sequence"].as_u64().unwrap();

    let list_snap = ok(&store, &suite, "projection_snapshot", &json!({"scope": {"type": "conversations"}}));
    assert_eq!(
        list_snap["records"][0]["entity_type"],
        "conversation_summary"
    );
    assert_eq!(list_snap["records"][0]["payload"]["id"], conv_id);

    let _ = ok(&store, &suite, "rename_conversation", &json!({"conversation_id": conv_id, "title": "Renamed Live"}));

    let waited = ok(&store, &suite, "projection_cursor_wait", &json!({
            "after": {"scope": {"type": "conversation", "conversation_id": conv_id}, "sequence": init_seq},
            "wait_ms": 50
        }));
    assert!(waited["sequence"].as_u64().unwrap() > init_seq);

    let suffix = ok(&store, &suite, "projection_event_suffix", &json!({
            "scope": {"type": "conversation", "conversation_id": conv_id},
            "after": {"scope": {"type": "conversation", "conversation_id": conv_id}, "sequence": init_seq},
            "limit": 256
        }));
    let events = suffix["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["mutation"]["type"], "conversation");
    assert_eq!(events[0]["mutation"]["mutation"]["type"], "set_title");
    assert_eq!(events[0]["mutation"]["mutation"]["title"], "Renamed Live");
    assert_eq!(
        suffix["next_cursor"]["sequence"],
        events[0]["cursor"]["sequence"]
    );
    for _ in 0..3 {
        store
            .append_event(&format!("__proj__:{conv_id}"), "projection", json!({}), 1)
            .unwrap();
    }
    let reset = ok(&store, &suite, "projection_event_suffix", &json!({"conversation_id": conv_id, "after_seq": 1}));
    assert_eq!(reset["resync_required"], true);
    assert_eq!(
        reset["events"][0]["mutation"]["mutation"]["type"],
        "invalidate_projection"
    );
    assert_eq!(
        reset["events"][0]["mutation"]["mutation"]["revision"],
        reset["next_cursor"]["sequence"]
    );

    // 3. Missing daemon RPCs
    let room_null = ok(&store, &suite, "reconcile_room_routing", &json!({"room_id": "r1", "submission_id": "missing", "at_ms": 100}));
    assert!(room_null.is_null());

    let owner = json!({"conversation_id": conv_id, "message_id": "m1", "part_id": "p1"});
    let deriv = ok(&store, &suite, "read_conversation_part_derivation", &json!({"owner": owner, "expected_conversation_revision": 2}));
    assert!(deriv.is_null());

    store
        .set_kv(
            &format!("tool_source_body:{conv_id}:m1:p1:item-1"),
            &json!("hello tool source"),
        )
        .unwrap();
    let ts_range = ok(&store, &suite, "read_conversation_tool_source_range", &json!({
            "owner": owner,
            "source_item_id": "item-1",
            "expected_conversation_revision": 2,
            "offset_bytes": 0,
            "limit_bytes": 5
        }));
    assert_eq!(ts_range["text"], "hello");
    assert_eq!(ts_range["next_offset_bytes"], 5);
    assert_eq!(ts_range["total_utf8_bytes"], 17);
    assert_eq!(ts_range["end_of_content"], false);

    // Terminal reception lifecycle
    let seal = json!({
        "protocol_version": 1,
        "identity": {"conversation_id": conv_id, "run_id": "run-t1", "assistant_message_id": "a1", "source_store_epoch": "ep1"},
        "entry_count": "1",
        "seal_digest": "a".repeat(64)
    });
    let r1 = ok(&store, &suite, "begin_receive_assistant_run_terminal", &json!({"source_host_id": "host-1", "seal": seal}));
    assert_eq!(r1["manifest_complete"], false);
    assert_eq!(r1["committed"], false);
    let r2 = ok(&store, &suite, "stage_assistant_run_terminal_manifest", &json!({"source_host_id": "host-1", "page": {"seal": seal, "after_entry": "0", "next_entry": "1", "complete": true, "entries": []}}));
    assert_eq!(r2["manifest_complete"], true);
    let r3 = ok(&store, &suite, "commit_received_assistant_run_terminal", &json!({"source_host_id": "host-1", "seal": seal}));
    assert_eq!(r3["committed"], true);

    // list_conversation_auxiliary_sources + runtime_task list_all
    let aux = ok(&store, &suite, "list_conversation_auxiliary_sources", &json!({"conversation_id": conv_id, "limit": 16}));
    assert!(aux["references"].is_array());
    let all_tasks = ok(&store, &suite, "runtime_task", &json!({"command": {"type": "list_all"}}));
    assert!(all_tasks.is_array());

    // Agent command queue lease cycle
    store
        .set_kv(
            &format!("agent_cmd_queue:{conv_id}"),
            &json!([{"command_id": "cmd-1", "payload_json": "{\"type\":\"test\"}"}]),
        )
        .unwrap();
    let claimed = ok(&store, &suite, "claim_next_agent_command", &json!({"session_id": conv_id, "lease_owner": "w1", "now_ms": 1000, "lease_until_ms": 5000}));
    assert_eq!(claimed["command_id"], "cmd-1");
    assert_eq!(claimed["delivery_attempt"], 1);
    let rel = ok(&store, &suite, "release_agent_command_lease", &json!({"session_id": conv_id, "command_id": "cmd-1", "lease_owner": "w1"}));
    assert_eq!(rel["released"], true);

    // UI tool, wake plan, task cancellation strict 2-key receipt, process owners, guidance, admission
    let ui_res = ok(&store, &suite, "execute_ui_tool", &json!({"input": {"effect_id": "e1", "request_id": "r1", "delivery": {}, "now_ms": 1000}}));
    assert_eq!(ui_res["type"], "completed");

    let wake = ok(&store, &suite, "load_mobile_task_wake_plan", &json!({"now_ms": 1000}));
    assert!(wake["candidates"].is_array());

    let cancel_eff = ok(&store, &suite, "execute_task_cancellation_for_effect", &json!({"request": {"payload": {"type": "cancel_task", "task_id": "t-1"}}, "now_ms": 1000}));
    assert_eq!(cancel_eff.as_object().unwrap().len(), 2);
    assert_eq!(cancel_eff["kind"], "applied");
    assert_eq!(cancel_eff["cancel_requested"], true);

    let plan = ok(&store, &suite, "inspect_cancellation_process_owners", &json!({
            "identity": {"conversation_id": conv_id, "expected_run_id": "r1", "assistant_message_id": "a1"},
            "control": {"session_id": conv_id, "turn_id": "r1", "payload": {"target_effect_id": "eff-9"}}
        }));
    let validated = ok(&store, &suite, "validate_cancellation_process_observations", &json!({"plan": plan, "current_process": {}, "observations": []}));
    assert_eq!(validated["effect_id"], "eff-9");
    assert_eq!(validated["session_id"], conv_id);

    let guidance = ok(&store, &suite, "queue_task_guidance", &json!({"task_id": "t-1", "message_id": "gm-1", "parent_session_id": conv_id, "parent_turn_id": "r1", "content": "focus", "enqueued_at_epoch_ms": 1234}));
    assert_eq!(guidance["status"], "accepted");

    let adm = ok(&store, &suite, "receive_remote_expert_parent_admission", &json!({"expected_source_host_id": "h1", "expected_source_store_epoch": "ep1", "admission": {"source_store_epoch": "ep1", "conversation_id": conv_id, "run_id": "r1"}}));
    assert_eq!(adm["admitted"], true);

    let no_ident = ok(&store, &suite, "read_admitted_remote_run_identity", &json!({"source_host_id": "h1", "client_id": "c1", "conversation_id": conv_id, "run_id": "r1", "assistant_message_id": "a1"}));
    assert!(no_ident.is_null());
}

#[test]
fn file_connection_model_selection_survives_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("nola.db");
    let config_file = dir.path().join("config.json");
    std::fs::write(&config_file, json!({"llm": {"connections": [{
        "id": "lan", "endpoint": "http://localhost:8081/v1", "protocol": "responses",
        "api_key": "synthetic-file-api-key",
        "models": [{"id": "qa:model", "context_window": 8192}]
    }, {"id": "env", "endpoint": "http://localhost:8083/v1", "api_key_env": "NOLA_UNUSED_TEST_TOKEN"},
        {"id": "anonymous", "endpoint": "http://localhost:8082/v1"}]}}).to_string()).unwrap();
    let send = |store: &Store, command: Value| {
        let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);
        dispatch_command(store, &suite, "model", &json!({"command": command}))
    };
    let configure = |ids: Value| {
        json!({"type": "configure_connection_models",
        "connection_id": "lan", "enabled_model_ids": ids})
    };
    {
        let store = Store::open(&path).unwrap();
        crate::config::apply_config_file(&store, &config_file).unwrap();
        for (id, has_key) in [("lan", true), ("env", true), ("anonymous", false)] {
            let snapshot = send(&store, json!({"type": "get_connection", "id": id})).unwrap();
            assert_eq!(
                snapshot["document"]["connection"]["credential_configured"],
                has_key
            );
            assert!(!snapshot.to_string().contains("synthetic-file-api-key"));
        }
        send(&store, configure(json!(["responses:qa:model"]))).unwrap();
    }
    let reopened = Store::open(&path).unwrap();
    let listed = send(&reopened, json!({"type": "list_profiles"})).unwrap();
    let profiles = listed["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 1);
    assert_eq!(profiles[0]["enabled"], true);
    assert_eq!(profiles[0]["model_name"], "qa:model");
    let source: Value = serde_json::from_str(profiles[0]["source_json"].as_str().unwrap()).unwrap();
    assert_eq!(source["connectionID"], "lan");
    assert_eq!(source["catalogKey"], "responses:qa:model");
    send(&reopened, configure(json!([]))).unwrap();
    let listed = send(&reopened, json!({"type": "list_profiles"})).unwrap();
    assert!(listed["profiles"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["enabled"] != true));
    assert!(send(
        &reopened,
        json!({"type": "configure_connection_models",
        "connection_id": "unknown", "enabled_model_ids": ["qa"]})
    )
    .is_err());
}

#[test]
fn model_connection_discover_enable_and_override_roundtrip() {
    let partial: nola_types::ModelCapabilities =
        serde_json::from_value(json!({"reasoning": true})).unwrap();
    assert!(!partial.sampling_parameters);
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    // 1. Save account + connection (matching MacModelConnectionService.create)
    let acct = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_account",
                "input": {
                    "id": "acct-openrouter",
                    "display_name": "OpenRouter",
                    "source": "manual",
                    "credential_ref": "account:00000000-0000-4000-8000-000000000001",
                    "state": "ready"
                }
            }
        }));
    assert_eq!(acct["revision"], 1);

    let conn = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_connection",
                "input": {
                    "id": "conn-openrouter",
                    "display_name": "OpenRouter",
                    "base_url": "https://openrouter.ai/api/v1",
                    "protocols": ["chat_completions"],
                    "account_id": "acct-openrouter",
                    "source": "manual",
                    "source_id": Value::Null,
                    "enabled": true
                }
            }
        }));
    assert_eq!(conn["revision"], 1);
    assert_eq!(conn["document"]["connection"]["id"], "conn-openrouter");

    // 2. Refresh catalog with AppleModelCatalogDiscovery entries (keyed by `model_id`, not `id`)
    let refreshed = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "refresh_connection_catalog",
                "connection_id": "conn-openrouter",
                "expected_revision": 1,
                "observed_at_ms": 1_795_782_200_000i64,
                "models": [
                    {
                        "model_id": "openrouter/free",
                        "display_name": "OpenRouter Free",
                        "protocol": "chat_completions",
                        "context_window": 128000,
                        "output_limit": 8192,
                        "modalities": ["text"],
                        "reasoning_levels": [],
                        "summary_supported": Value::Null,
                        "execution_capabilities": {
                            "toolCalls": true,
                            "imageInput": false,
                            "reasoning": false,
                            "samplingParameters": true
                        }
                    },
                    {
                        "model_id": "qwen/qwen3-coder:free",
                        "display_name": "Qwen3 Coder",
                        "protocol": "chat_completions",
                        "context_window": Value::Null,
                        "output_limit": Value::Null,
                        "modalities": ["text"],
                        "reasoning_levels": [],
                        "summary_supported": Value::Null,
                        "execution_capabilities": Value::Null
                    }
                ]
            }
        }));
    assert_eq!(refreshed["revision"], 2);
    assert_eq!(
        refreshed["document"]["catalog"]["models"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        refreshed["document"]["catalog"]["models"][0]["model_id"],
        "openrouter/free"
    );

    // 2b. Before any model is enabled (zero canonical `model` records), `list_profiles` must
    // return an empty array and MUST NOT fall back to Web-UI camelCase profiles missing canonical fields.
    let before_enable_profiles = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    assert!(
        before_enable_profiles["profiles"]
            .as_array()
            .unwrap()
            .is_empty(),
        "list_profiles must return empty when no canonical model profiles are enabled, got: {}",
        before_enable_profiles["profiles"]
    );

    // 3. Disconnect & reconnect preserves catalog
    let disconnected = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_connection",
                "input": {
                    "id": "conn-openrouter",
                    "display_name": "OpenRouter",
                    "base_url": "https://openrouter.ai/api/v1",
                    "protocols": ["chat_completions"],
                    "account_id": "acct-openrouter",
                    "source": "manual",
                    "source_id": Value::Null,
                    "enabled": false
                }
            }
        }));
    assert_eq!(
        disconnected["document"]["catalog"]["models"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_connection",
                "input": {
                    "id": "conn-openrouter",
                    "display_name": "OpenRouter",
                    "base_url": "https://openrouter.ai/api/v1",
                    "protocols": ["chat_completions"],
                    "account_id": "acct-openrouter",
                    "source": "manual",
                    "source_id": Value::Null,
                    "enabled": true
                }
            }
        }));

    // 4. Enable both models -> materializes canonical `model` profiles readable by macOS
    let enabled = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "configure_connection_models",
                "connection_id": "conn-openrouter",
                "enabled_model_ids": [
                    "chat_completions:openrouter/free",
                    "chat_completions:qwen/qwen3-coder:free"
                ],
                "selected_model_id": Value::Null
            }
        }));
    assert_eq!(enabled["ok"], true);

    let listed = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    let profiles = listed["profiles"].as_array().unwrap();
    assert_eq!(profiles.len(), 2);
    for p in profiles {
        assert_eq!(p["provider"], "openai-compatible");
        assert_eq!(p["runtime"], "remote");
        assert_eq!(p["enabled"], true);
        let src: Value = serde_json::from_str(p["source_json"].as_str().unwrap()).unwrap();
        assert_eq!(src["schemaVersion"], 1);
        assert_eq!(src["connectionID"], "conn-openrouter");
        assert_eq!(src["wireProtocol"], "chat_completions");
        assert!(src["catalogKey"]
            .as_str()
            .unwrap()
            .starts_with("chat_completions:"));
        assert_eq!(
            src["executionCapabilities"]["samplingParameters"],
            src["catalogKey"] == "chat_completions:openrouter/free"
        );
    }

    // 5. Override capability returns full snapshot and updates profile
    let overridden = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "set_connection_capability_override",
                "connection_id": "conn-openrouter",
                "model_id": "qwen/qwen3-coder:free",
                "protocol": "chat_completions",
                "capabilities": {
                    "toolCalls": false,
                    "imageInput": false,
                    "reasoning": true,
                    "samplingParameters": false
                }
            }
        }));
    assert_eq!(
        overridden["document"]["connection"]["id"],
        "conn-openrouter"
    );
    assert_eq!(
        overridden["document"]["capability_assessments"][0]["model_id"],
        "qwen/qwen3-coder:free"
    );

    // 6. Uncheck one model -> soft-deletes it from active list_profiles
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "configure_connection_models",
                "connection_id": "conn-openrouter",
                "enabled_model_ids": ["chat_completions:openrouter/free"],
                "selected_model_id": Value::Null
            }
        }));
    let listed_after = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    assert_eq!(listed_after["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(listed_after["profiles"][0]["model_name"], "openrouter/free");

    // 7. Verify snapshot slimness (no duplicate catalog inside document.connection or top-level)
    let fetched = ok(&store, &suite, "model", &json!({"command": {"type": "get_connection", "id": "conn-openrouter"}}));
    assert!(
        fetched["document"]["connection"].get("catalog").is_none(),
        "document.connection must not duplicate catalog payload"
    );
    assert!(
        fetched.get("catalog").is_none(),
        "top-level snapshot must not duplicate catalog outside document"
    );
    assert_eq!(
        fetched["document"]["catalog"]["models"]
            .as_array()
            .unwrap()
            .len(),
        2
    );

    // 8. Save connection with clear_catalog=true resets catalog on endpoint change
    let edited = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_connection",
                "clear_catalog": true,
                "input": {
                    "id": "conn-openrouter",
                    "display_name": "OpenRouter Renamed",
                    "base_url": "https://new-gateway.example.invalid/v1",
                    "protocols": ["responses"],
                    "account_id": "acct-openrouter",
                    "source": "manual",
                    "source_id": Value::Null,
                    "enabled": true
                }
            }
        }));
    assert_eq!(
        edited["document"]["connection"]["display_name"],
        "OpenRouter Renamed"
    );
    assert!(edited["document"]["catalog"].is_null());

    // 9. delete_connection removes connection, soft-deletes linked profiles, cleans applied_config & unreferenced account
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_account",
                "input": {
                    "id": "acct-openrouter",
                    "display_name": "OpenRouter",
                    "source": "manual",
                    "credential_ref": "account:test-ref",
                    "state": "ready"
                }
            }
        }));
    let deleted = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "delete_connection",
                "id": "conn-openrouter",
                "delete_account": true
            }
        }));
    assert_eq!(deleted["ok"], true);
    assert_eq!(deleted["deleted"], true);
    assert_eq!(deleted["removed_profiles"], 1);
    assert_eq!(deleted["deleted_account_id"], "acct-openrouter");

    let conns_after_delete = ok(&store, &suite, "model", &json!({"command": {"type": "list_connections"}}));
    assert!(
        !conns_after_delete["connections"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["document"]["connection"]["id"] == "conn-openrouter"),
        "deleted connection must not reappear in list_connections"
    );
    let profiles_after_delete = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    assert!(
        !profiles_after_delete["profiles"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["model_name"] == "openrouter/free"),
        "profiles belonging to deleted connection must be soft-deleted, got: {}",
        profiles_after_delete["profiles"]
    );
    let accts_after_delete = ok(&store, &suite, "model", &json!({"command": {"type": "list_accounts"}}));
    assert!(
        accts_after_delete["accounts"]
            .as_array()
            .unwrap()
            .is_empty(),
        "unreferenced account must be deleted when delete_account=true"
    );
}

#[test]
fn automation_occurrence_has_one_winner_across_connections() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("automation.db");
    let stores = [Store::open(&db).unwrap(), Store::open(&db).unwrap()];
    let start = std::sync::Barrier::new(stores.len());
    let results = std::thread::scope(|scope| {
        let workers = stores.iter().enumerate().map(|(i, store)| {
            let suite = ModulesSuite::new(store.clone(), dir.path().into(), None);
            let start = &start;
            scope.spawn(move || {
                let execute = |args| dispatch_command(store, &suite, "automation", &args).unwrap();
                start.wait();
                let run = execute(json!({"operation":"enqueue","id":format!("run-{i}"),
                    "automation_id":"daily","occurrence_key":"2026-12-01"}));
                start.wait();
                let token = format!("lease-{i}");
                let claim = execute(json!({"operation":"claim","id":run["id"],"lease_token":token,"now_ms":100}));
                (run["id"].clone(), claim, token)
            })
        }).collect::<Vec<_>>();
        workers
            .into_iter()
            .map(|w| w.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results[0].0, results[1].0);
    let winners = results
        .iter()
        .filter(|(_, claim, _)| claim == true)
        .collect::<Vec<_>>();
    assert_eq!(winners.len(), 1);
    let (id, _, token) = winners[0];
    let store = &stores[0];
    let suite = ModulesSuite::new(store.clone(), dir.path().into(), None);
    let execute = |args| dispatch_command(store, &suite, "automation", &args).unwrap();
    assert_eq!(
        execute(json!({"operation":"retry","id":id,"lease_token":"wrong","now_ms":101})),
        false
    );
    assert_eq!(
        execute(json!({"operation":"complete","id":id,"lease_token":token,"now_ms":102})),
        true
    );
    assert_eq!(
        execute(json!({"operation":"heartbeat","id":id,"lease_token":token,"now_ms":103})),
        false
    );
    assert_eq!(
        execute(json!({"operation":"load","id":id}))["status"],
        "succeeded"
    );
}

#[test]
fn list_activity_includes_waiting_and_automation_runs_and_filters_by_source() {
    let TestAppEnv { dir, store, suite } = TestAppEnv::new();

    let now = now_ms();
    store
        .upsert_session(&Session {
            id: "conv-wait".into(),
            title: "Waiting Chat".into(),
            workspace_root: dir.path().display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: now - 2_000,
            updated_at_ms: now - 1_000,
        })
        .unwrap();
    store
        .set_kv("open_waits:conv-wait", &json!([{"wait_id": "w-1"}]))
        .unwrap();
    store
        .upsert_session(&Session {
            id: "conv-done".into(),
            title: "Done Chat".into(),
            workspace_root: dir.path().display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: now - 3_000,
            updated_at_ms: now - 2_000,
        })
        .unwrap();
    suite
        .upsert_record(
            "automation_run",
            "auto-run-1",
            &json!({
                "id": "auto-run-1",
                "automation_id": "auto-daily",
                "title": "Daily Digest",
                "summary": "Generated digest",
                "status": "completed",
                "scheduled_for_ms": now,
                "updated_at_ms": now
            }),
        )
        .unwrap();

    // Seed a running background subagent (`durable_task`)
    store
        .put_module_record(
            "durable_task",
            "bg-task-1",
            &json!({
                "task_id": "bg-task-1",
                "parent_session_id": "conv-done",
                "title": "Code Review Subagent",
                "status": "running",
                "progress": "Checked 4/6 files",
                "created_at_ms": now - 500,
                "updated_at_ms": now - 100
            }),
        )
        .unwrap();

    // Default feed excludes ordinary idle chat sessions (`conv-done`), while surfacing
    // waiting items (`attention`), running background tasks (`running`), and automation outcomes (`outcome`).
    let all = ok(&store, &suite, "list_activity", &json!({"needs_response": false}));
    let entries = all["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[0]["id"], "conv-wait");
    assert_eq!(entries[0]["section"], "attention");
    assert_eq!(entries[0]["needs_response"], true);
    assert_eq!(entries[1]["id"], "bg-task-1");
    assert_eq!(entries[1]["section"], "running");
    assert_eq!(entries[1]["progress_text"], "Checked 4/6 files");
    assert_eq!(entries[2]["id"], "auto-run-1");
    assert_eq!(entries[2]["section"], "outcome");
    assert_eq!(entries[2]["source"], "automation");
    assert!(
        !entries.iter().any(|e| e["id"] == "conv-done"),
        "ordinary idle chat sessions must not clutter the default activity feed"
    );

    // Explicit source == "conversation" preserves 2.0.0 compatibility and includes idle chats
    let conv_only = ok(&store, &suite, "list_activity", &json!({"source": "conversation"}));
    let conv_entries = conv_only["entries"].as_array().unwrap();
    assert!(conv_entries.iter().any(|e| e["id"] == "conv-done"));

    // source == "background" includes durable_task + automation_run
    let bg_only = ok(&store, &suite, "list_activity", &json!({"source": "background"}));
    let bg_entries = bg_only["entries"].as_array().unwrap();
    assert_eq!(bg_entries.len(), 2);
    assert!(bg_entries.iter().any(|e| e["id"] == "bg-task-1"));
    assert!(bg_entries.iter().any(|e| e["id"] == "auto-run-1"));

    // needs_response == true filters ONLY to waiting/attention items
    let waiting_only = ok(&store, &suite, "list_activity", &json!({"needs_response": true}));
    let wait_entries = waiting_only["entries"].as_array().unwrap();
    assert_eq!(wait_entries.len(), 1);
    assert_eq!(wait_entries[0]["id"], "conv-wait");

    // source == "automation" filters strictly to automation runs
    let auto_only = ok(&store, &suite, "list_activity", &json!({"source": "automation"}));
    let auto_entries = auto_only["entries"].as_array().unwrap();
    assert_eq!(auto_entries.len(), 1);
    assert_eq!(auto_entries[0]["source"], "automation");
}

#[test]
fn query_automation_occurrences_computes_real_scheduled_timestamps() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    // 2026-06-01T08:00:00Z (Monday)
    let after_ms = chrono::DateTime::parse_from_rfc3339("2026-06-01T08:00:00Z")
        .unwrap()
        .timestamp_millis();
    let through_ms = after_ms + 65 * 86_400_000;

    // Daily at 09:30 UTC
    let daily = ok(&store, &suite, "query_automation_occurrences", &json!({
            "input": {
                "automation_id": "a-daily",
                "frequency": "daily",
                "time": "09:30",
                "timezone": "UTC",
                "after_ms": after_ms,
                "through_ms": through_ms,
                "limit": 2
            }
        }));
    let occs = daily["occurrences"].as_array().unwrap();
    assert_eq!(occs.len(), 2);
    let expected_first = chrono::DateTime::parse_from_rfc3339("2026-06-01T09:30:00Z")
        .unwrap()
        .timestamp_millis();
    assert_eq!(occs[0]["scheduled_for_ms"].as_i64(), Some(expected_first));
    assert_eq!(
        occs[1]["scheduled_for_ms"].as_i64(),
        Some(expected_first + 86_400_000)
    );

    // Weekly on Wednesday (ISO 3) at 10:00 UTC
    let weekly = ok(&store, &suite, "query_automation_occurrences", &json!({
            "input": {
                "automation_id": "a-weekly",
                "frequency": "weekly",
                "time": "10:00",
                "weekday": 3,
                "timezone": "UTC",
                "after_ms": after_ms,
                "through_ms": through_ms,
                "limit": 1
            }
        }));
    let expected_wed = chrono::DateTime::parse_from_rfc3339("2026-06-03T10:00:00Z")
        .unwrap()
        .timestamp_millis();
    assert_eq!(
        weekly["occurrences"][0]["scheduled_for_ms"].as_i64(),
        Some(expected_wed)
    );

    // Hourly, Monthly, Interval
    for (freq, extra) in [
        ("hourly", json!({"minute": 15})),
        ("monthly", json!({"day_of_month": 15, "time": "12:00"})),
        ("interval", json!({"interval_minutes": 30})),
    ] {
        let mut inp = json!({
            "automation_id": format!("a-{freq}"),
            "frequency": freq,
            "timezone": "UTC",
            "after_ms": after_ms,
            "through_ms": through_ms,
            "limit": 2
        });
        for (k, v) in extra.as_object().unwrap() {
            inp[k] = v.clone();
        }
        let res = ok(&store, &suite, "query_automation_occurrences", &json!({"input": inp}));
        let arr = res["occurrences"].as_array().unwrap();
        assert_eq!(
            arr.len(),
            2,
            "frequency {freq} should produce 2 occurrences"
        );
        assert!(arr[0]["scheduled_for_ms"].as_i64().unwrap() > after_ms);
        assert!(
            arr[1]["scheduled_for_ms"].as_i64().unwrap()
                > arr[0]["scheduled_for_ms"].as_i64().unwrap()
        );
    }
}

#[test]
fn load_today_facts_and_model_connections_and_draft_ds_override() {
    let TestAppEnv { dir, store, suite } = TestAppEnv::new();

    let now = now_ms();
    store
        .upsert_session(&Session {
            id: "conv-today".into(),
            title: "Morning Sync".into(),
            workspace_root: dir.path().display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        })
        .unwrap();
    let today = ok(&store, &suite, "load_today_facts", &json!({}));
    assert!(today["date"].is_string());
    assert!(today["facts"].is_array());
    let conv = &today["conversations"][0];
    assert_eq!(conv["conversation_id"], "conv-today");
    assert_eq!(conv["title"], "Morning Sync");
    assert_eq!(conv["updated_at_ms"], now);
    assert_eq!(conv["needs_response"], false);
    assert!(conv["active_run"].is_null());
    assert!(conv["permission_projection"].is_null());
    assert!(conv["open_waits"].is_array());
    assert!(conv["owned_task_waits"].is_array());
    assert!(conv["owned_task_permissions"].is_array());
    assert!(conv["expert_contexts"].is_array());

    // Config-only connection is returned inside canonical document envelope
    let mut cfg = crate::config::AppliedConfig::default();
    cfg.llm.connections.push(crate::config::ConnectionConfig {
        id: "cfg-only".into(),
        endpoint: "https://api.example.invalid/v1".into(),
        protocol: Some("responses".into()),
        provider: None,
        api_key: None,
        api_key_env: None,
        models: vec![crate::config::ModelEntry {
            id: "gpt-5".into(),
            context_window: None,
            compact_threshold_tokens: None,
            max_output_tokens: None,
            temperature: None,
            top_p: None,
            top_k: None,
            reasoning_effort: None,
            capabilities: None,
        }],
    });
    crate::config::save_applied_config(&store, &cfg).unwrap();

    let listed = ok(&store, &suite, "model", &json!({"command": {"type": "list_connections"}}));
    let conns = listed["connections"].as_array().unwrap();
    let cfg_snap = conns
        .iter()
        .find(|c| c["document"]["connection"]["id"] == "cfg-only")
        .expect("cfg-only connection should be wrapped in canonical snapshot");
    assert_eq!(cfg_snap["document"]["format_version"], 1);
    assert_eq!(
        cfg_snap["document"]["connection"]["base_url"],
        "https://api.example.invalid/v1"
    );
    assert_eq!(cfg_snap["document"]["connection"]["enabled"], true);

    let got = ok(&store, &suite, "model", &json!({"command": {"type": "get_connection", "id": "cfg-only"}}));
    assert_eq!(got["document"]["format_version"], 1);
    assert_eq!(got["document"]["connection"]["id"], "cfg-only");

    // import_connection also syncs cfg.llm.connections
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "import_connection",
                "connection": {
                    "id": "imp-conn",
                    "display_name": "Imported",
                    "base_url": "https://imp.example.invalid/v1",
                    "protocols": ["chat_completions"],
                    "source": "open_code",
                    "enabled": true
                },
                "models": ["llama-3.3"]
            }
        }));
    let reloaded = crate::config::load_active_config(&store);
    assert!(reloaded.llm.connections.iter().any(|c| c.id == "imp-conn"));

    suite.upsert_record("data_source", "ds-1", &json!({"id":"ds-1"})).unwrap();
    // Draft conversation data_source override succeeds without persisted session
    let ds_ov = ok(&store, &suite, "data_source", &json!({
            "command": {
                "type": "set_conversation_override",
                "conversation_id": "unsaved-draft-1",
                "source_id": "ds-1",
                "value": "enabled"
            }
        }));
    assert_eq!(ds_ov, json!(true));

    // Exercise the two clients' selection endpoints with a verified copy of the same source.
    for (policy, default, selection, authorized, enabled, usable) in [
        (Some("blocked"), true, "enabled", true, false, false),
        (
            Some("conversationOptIn"),
            true,
            "inherit",
            true,
            false,
            false,
        ),
        (Some("opt_in"), false, "enabled", true, true, true),
        (Some("askWhenRelevant"), true, "inherit", true, false, false),
        (Some("defaultEnabled"), false, "inherit", true, true, true),
        (Some("defaultEnabled"), true, "disabled", true, false, false),
        (Some("defaultEnabled"), true, "inherit", false, false, false),
        (Some("read_only"), false, "inherit", true, false, false),
        (None, true, "inherit", true, true, true),
        (Some("unrecognized"), true, "enabled", true, false, false),
    ] {
        let mut record = json!({
            "id":"ds-1", "lifecycle":"ready", "default_enabled": default,
            "authorization":{"state":if authorized { "authorized" } else { "not_determined" }},
            "validation":{"status":"verified"},
            "read_state":{"status":"ready","content_reference":{"id":"synthetic"}}
        });
        if let Some(policy) = policy {
            record["access_policy"] = json!(policy);
        }
        suite.upsert_record("data_source", "ds-1", &record).unwrap();
        let invoke = |command: Value| {
            ok(&store, &suite, "data_source", &json!({"command":command}))
        };
        invoke(
            json!({"type":"set_conversation_override", "conversation_id":"unsaved-draft-1", "source_id":"ds-1", "value":selection}),
        );
        let canonical =
            invoke(json!({"type":"resolve_for_conversation","conversation_id":"unsaved-draft-1"}));
        assert_eq!(canonical[0]["enabled"], enabled, "{policy:?} {selection}");
        assert_eq!(canonical[0]["usable"], usable);
        assert_eq!(!canonical[0]["content_reference"].is_null(), usable);
        let alternate =
            invoke(json!({"type":"resolve_sources","conversation_id":"unsaved-draft-1"}));
        assert_eq!(alternate["sources"][0]["effective_enabled"], enabled);
    }
    // A targeted edit replaces this source's older explicit deny without touching peers.
    let key = "conv_data_sources:unsaved-draft-1";
    store.set_kv(key, &json!({"disabled":["peer", {"sourceId":"ds-1"}], "enabledIds":["unrelated"]})).unwrap();
    ok(&store, &suite, "data_source", &json!({"command":{
        "type":"set_conversation_override","conversation_id":"unsaved-draft-1","source_id":"ds-1","value":"enabled"
    }}));
    assert_eq!(store.get_kv(key).unwrap(), Some(json!({"disabled":["peer"], "enabledIds":["unrelated"]})));
    // Both a direct conversation and its expert must inherit the parent's data restrictions.
    let parent = "source-parent";
    let child = "source-child";
    super::conversation_access::bind_child(&store, child, parent).unwrap();
    for (kind, config, blocked_group) in [
        ("local_file", json!({"location_kind":"local_path","location":"file:///synthetic.txt"}), "files"),
        ("http", json!({"location_kind":"http_url","location":"https://example.invalid/list"}), "web"),
        ("http", json!({"location_kind":"http_url","parameters":{"metadataJSON":r#"{"source":{"kind":"calendarFeed"}}"#}}), "calendar"),
        ("platform", json!({"parameters":{"source_kind":"calendar"}}), "calendar"),
        ("platform", json!({"location":"platform:calendar"}), "calendar"),
        ("platform", json!({"location":"platform:reminders"}), "calendar"),
    ] {
        let record = json!({"id":"ds-1","kind":kind,"configuration":config,"access_policy":"defaultEnabled","privacy":"local-only","lifecycle":"ready",
            "validation":{"status":"verified"},"read_state":{"status":"ready","content_reference":{"id":"synthetic"}}});
        suite.upsert_record("data_source", "ds-1", &record).unwrap();
        let resolve = |cloud| ok(&store, &suite, "data_source", &json!({"command":{"type":"resolve_for_conversation","conversation_id":child,"discloses_to_cloud":cloud}}))[0].clone();
        assert_eq!(resolve(true)["policy_reason"], "cloud_disclosure_denied");
        assert_eq!(resolve(false)["usable"], true);
        assert!(!super::conversation_source_allowed(&store,child,"ds-1",true).unwrap());
        let set = |allowed| ok(&store, &suite, "set_conversation_access", &json!({"conversation_id":parent,"group":blocked_group,"allowed":allowed}));
        set(false);
        let denied = resolve(false);
        assert_eq!(denied["policy_reason"], "conversation_access_denied");
        for field in ["enabled","usable","should_refresh","can_select"] { assert_eq!(denied[field], false); }
        assert!(denied["content_reference"].is_null());
        assert!(!super::conversation_source_allowed(&store,child,"ds-1",false).unwrap());
        set(true);
        assert!(super::conversation_source_allowed(&store,child,"ds-1",false).unwrap());
    }
    let source = json!({"id":"ds-1","kind":"local_file","access_policy":"conversationOptIn"});
    suite.upsert_record("data_source", "ds-1", &source).unwrap();
    store.set_kv(&format!("ds_override:{child}:ds-1"), &json!(true)).unwrap();
    assert!(!super::conversation_source_allowed(&store,child,"ds-1",false).unwrap());
    store.set_kv(&format!("conv_data_sources:{parent}"), &json!(["ds-1"])).unwrap();
    assert!(super::conversation_source_allowed(&store,child,"ds-1",false).unwrap());
    store.set_kv(&format!("ds_override:{parent}:ds-1"), &json!(false)).unwrap();
    assert!(!super::conversation_source_allowed(&store,child,"ds-1",false).unwrap());
    assert!(!super::conversation_source_allowed(&store,child,"absent",false).unwrap());
}

#[test]
fn resend_expert_host_peer_and_missing_ffi_commands_and_goals_work() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    // 1. prepare_in_place_resend normalizes experts with non-null participant_id & context_conversation_id
    store
        .append_event(
            "conv-1",
            "user_message",
            json!({"id": "m-1", "content": "initial"}),
            100,
        )
        .unwrap();
    let in_place = ok(&store, &suite, "prepare_in_place_resend", &json!({
            "input": {
                "operation_id": "op-1",
                "conversation_id": "conv-1",
                "message_id": "m-1",
                "edited_text": "hello",
                "selected_experts": [{"agent_id": "analyst", "participant_id": Value::Null, "context_conversation_id": Value::Null}]
            }
        }));
    assert!(in_place["experts"][0]["participant_id"].is_string());
    assert!(in_place["experts"][0]["context_conversation_id"].is_string());

    // 2. prepare_edited_resend & load_prepared_edited_resend return ApplePreparedEditedResend directly
    let edited = ok(&store, &suite, "prepare_edited_resend", &json!({
            "input": {
                "operation_id": "ed-1",
                "source_conversation_id": "conv-src",
                "source_message_id": "msg-1",
                "expected_source_revision": 1,
                "expected_source_message_revision": 1,
                "edited_text": "revised prompt",
                "target_conversation_id": "conv-tgt",
                "title": "Branched",
                "created_at_ms": 1000
            }
        }));
    assert_eq!(edited["input"]["target_conversation_id"], "conv-tgt");
    assert_eq!(edited["source"]["conversation_id"], "conv-src");
    assert!(edited["user_message_id"].is_string());
    assert!(edited["assistant_message_id"].is_string());
    assert_eq!(edited["run_id"], "ed-1");
    assert!(edited["admitted_run_id"].is_null());

    let loaded_ed = ok(&store, &suite, "load_prepared_edited_resend", &json!({"conversation_id": "conv-tgt"}));
    assert_eq!(loaded_ed["run_id"], "ed-1");

    // 3. host_expert_template_operation: readable_templates + peer ops
    let readable = ok(&store, &suite, "host_expert_template_operation", &json!({"operation": {"kind": "readable_templates", "authority": {"actor": {"kind": "local_user", "id": "local"}, "request_host_id": Value::Null}}}));
    assert!(readable["revision"].as_i64().unwrap() >= 1);
    assert!(readable["templates"].is_array());

    for op_val in [
        json!({"kind": "derive_peer_authority", "request": {"host_id": "h1"}}),
        json!({"kind": "peer_directory", "source_context_id": "ctx-1", "source_run_id": "r-1"}),
        json!({"kind": "load_peer", "room_id": "room-1", "exchange_id": "ex-1"}),
        json!({"kind": "load_peer_for_submission", "room_id": "room-1", "exchange_id": "ex-1"}),
        json!({"kind": "load_peer_for_effect", "request": {"payload": {"input": {"exchange_id": "ex-1"}}}}),
        json!({"kind": "peer_task_action", "request": {"session_id":"ctx-1","payload": {"call_id":"list-1", "input": {"action": "directory"}}}}),
        json!({"kind": "clarify_peer", "exchange_id": "ex-1", "text": "clarification"}),
        json!({"kind": "abort_peer_task_preparation", "exchange_id": "ex-1","request":{"session_id":"ctx-1"}}),
        json!({"kind": "load_child_instructions", "conversation_id": "conv-1", "expected_run_id": "r-1"}),
        json!({"kind": "load_prepared_resend", "conversation_id": "conv-tgt"}),
    ] {
        let res = dispatch_command(
            &store,
            &suite,
            "host_expert_template_operation",
            &json!({"operation": op_val}),
        );
        assert!(
            res.is_ok(),
            "expert host op {:?} failed: {:?}",
            op_val["kind"],
            res
        );
    }

    for kind in ["preview_peer", "admit_peer"] {
        let result = dispatch_command(
            &store,
            &suite,
            "host_expert_template_operation",
            &json!({
                "operation": {"kind": kind, "input": {"source_context_id":"ctx-1", "target_participant_id":"p-1"}}
            }),
        );
        assert_eq!(result.unwrap_err().0, "not_found");
    }

    let room = nola_types::AgentRoom {
        id: "room-scoped".into(),
        name: "Room".into(),
        session_id: "parent".into(),
        workspace_root: String::new(),
        participant_expert_ids: vec!["expert".into()],
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    suite.upsert_record("agent_room", &room.id, &room).unwrap();
    store.set_kv("room_participants:room-scoped", &json!([{
        "id": "member", "agent_id": "expert", "agent_revision": 7, "context_conversation_id": "child", "active": true
    }])).unwrap();
    let preview = |source| {
        dispatch_command(
            &store,
            &suite,
            "host_expert_template_operation",
            &json!({
                "operation": {"kind": "preview_peer", "input": {"source_context_id":source, "target_participant_id":"member"}}
            }),
        )
    };
    assert_eq!(preview("child").unwrap_err().0, "not_found");
    assert_eq!(
        preview("parent").unwrap_err().0,
        "configuration_unavailable"
    );
    suite
        .upsert_record(
            "expert_peer",
            "expert",
            &json!({"revision":7,"availability":"active","defaults":{},"model_override":"profile"}),
        )
        .unwrap();
    store
        .upsert_session(&Session {
            id: "child".into(),
            title: "Expert".into(),
            workspace_root: String::new(),
            model_id: None,
            model_connection: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();
    store
        .set_kv(
            &crate::web_api::session_meta_key("child"),
            &json!({"configurationRevision":9}),
        )
        .unwrap();
    suite.upsert_record("model", "profile", &json!({"id":"profile","enabled":true,"revision":3,"provider":"openai","model_name":"configured-model","runtime":"remote","parameters_json":"{}"})).unwrap();
    let peer = preview("parent").unwrap()["participants"][0].clone();
    assert_eq!(peer["participant"]["agent_revision"], 7);
    assert_eq!(peer["context_configuration_revision"], 9);
    assert_eq!(peer["model_declaration"]["profile_revision"], 3);
    assert_eq!(peer["model_declaration"]["model_name"], "configured-model");

    let refusal = dispatch_command(&store, &suite, "host_expert_template_operation", &json!({"operation":{
        "kind":"admit_peer", "input":{"source_context_id":"parent","target_participant_id":"member","call_id":"x"},
        "context":{"selections":[{"context_conversation_id":"child","context_configuration_revision":9,
            "model_profile":{"profile_id":"profile","admitted_revision":3}}]}
    }})).unwrap_err();
    assert_eq!(refusal.0, "expert_worker_unavailable");
    assert!(store.get_kv("peer_exchange:x").unwrap().is_none());
    assert!(store.get_kv("peer_task:x").unwrap().is_none());

    // 4. Goal execution contracts matching MacApplicationPort
    let goal_prep = ok(&store, &suite, "prepare_goal_execution", &json!({"conversation_id": "conv-g1", "goal_id": "goal-1"}));
    assert_eq!(goal_prep["identity"]["conversation_id"], "conv-g1");
    assert_eq!(goal_prep["identity"]["goal_id"], "goal-1");
    assert_eq!(
        goal_prep["template"]["core_config"]["turn_identity"]["host_invocation"]["primary"]["kind"],
        "native"
    );
    let goal_run_id = goal_prep["identity"]["run_id"].as_str().unwrap();
    let goal_owner = ok(&store, &suite, "load_goal_execution_owner", &json!({"conversation_id": "conv-g1", "goal_id": "goal-1", "run_id": goal_run_id}));
    assert_eq!(goal_owner["goal_id"], "goal-1");
    assert_eq!(goal_owner["run_id"], goal_run_id);
    assert!(!goal_owner["contract_id"].as_str().unwrap().is_empty());
    assert!(!goal_owner["assistant_message_id"]
        .as_str()
        .unwrap()
        .is_empty());
    assert!(!goal_owner["control_token"].as_str().unwrap().is_empty());

    // 5. Missing local FFI commands & interrupt submission
    store
        .set_kv(
            "committed_run:run-int",
            &json!({
                "conversation_id": "conv-1",
                "session_id": "conv-1",
                "turn_id": "run-int",
                "turn_status": "running",
                "sequence": 1,
                "pending_permissions": [],
                "requests": []
            }),
        )
        .unwrap();
    let interrupted = ok(&store, &suite, "reduce_and_commit_active_submission", &json!({
            "input": {
                "conversation_id": "conv-1",
                "run_id": "run-int",
                "submission": {"type": "interrupt", "cancellation_id": "c-1", "reason": "user_stop"}
            }
        }));
    assert_eq!(interrupted["control"]["turn_status"], "cancelled");

    let trace_page = ok(&store, &suite, "load_exact_run_trace_replay", &json!({
            "conversation_id": "conv-1",
            "run_id": "run-int",
            "assistant_message_id": "run-int:assistant",
            "after_sequence": 0,
            "limit": 256
        }));
    let keys: HashSet<&str> = trace_page
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        HashSet::from(["trace_id", "through_sequence", "next_sequence", "events"])
    );

    let child_win = ok(&store, &suite, "load_task_child_conversation_window", &json!({
            "destination": {
                "task_id": "t-1",
                "parent_conversation_id": "conv-1",
                "parent_run_id": "r-1",
                "child_conversation_id": "child-conv-1",
                "child_run_id": "cr-1"
            },
            "limit": 30
        }));
    assert_eq!(child_win["projection"]["conversation_id"], "child-conv-1");
    assert_eq!(
        child_win["projection"]["execution_ownership"]["kind"],
        "task_child"
    );

    let orphan = ok(&store, &suite, "recover_observed_orphaned_run", &json!({"conversation_id": "conv-1", "expected_run_id": "run-int"}));
    assert_eq!(orphan["recovered"], true);

    // Memory worker job lifecycle
    store
        .set_kv(
            "memory_jobs:conv-1",
            &json!([{"id": "mj-1", "conversation_id": "conv-1", "status": "pending"}]),
        )
        .unwrap();
    let jobs = ok(&store, &suite, "query_claimable_memory_jobs", &json!({"input": {"conversation_id": "conv-1", "now_epoch_ms": now_ms()}}));
    assert_eq!(jobs.as_array().unwrap().len(), 1);
    let plan = ok(&store, &suite, "build_memory_worker_plan", &json!({"input": {"conversation_id": "conv-1", "job_id": "mj-1"}}));
    assert!(plan["input_watermark"].is_string());

    for sub in [
        json!({"type": "claim_memory_worker", "job_id": "mj-1", "worker_id": "w1", "ownership_token": "tok-1"}),
        json!({"type": "heartbeat_memory_worker", "job_id": "mj-1", "ownership_token": "tok-1"}),
        json!({"type": "memory_worker_completed", "job_id": "mj-1", "ownership_token": "tok-1", "completion_watermark": "seq:0", "output": {"memories": []}}),
    ] {
        let res = ok(&store, &suite, "reduce_and_commit_idle_submission", &json!({"input": {"conversation_id": "conv-1", "submission": sub}}));
        assert_eq!(res["ok"], true);
    }
}

#[test]
fn list_profiles_overlays_fresher_connection_catalog_without_rediscover() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    // Seed a connection whose catalog already has /props reasoning metadata (observed_at_ms = 2000),
    // while the stored model profile is stale from an earlier sync (updated_at_ms = 1000, reasoning=false).
    suite
        .upsert_record(
            "model_connection",
            "conn-local",
            &json!({
                "id": "conn-local",
                "display_name": "local",
                "base_url": "http://192.168.31.18:8081/v1",
                "protocols": ["chat_completions"],
                "enabled": true,
                "revision": 2,
                "updated_at_ms": 2000,
                "catalog": {
                    "observed_at_ms": 2000,
                    "source": "discovery",
                    "models": [{
                        "model_id": "qwen3.8-flash-next-iq3_s",
                        "display_name": "qwen3.8-flash-next-iq3_s",
                        "protocol": "chat_completions",
                        "context_window": 262144,
                        "output_limit": 16384,
                        "reasoning_levels": ["none", "low", "medium", "high"],
                        "execution_capabilities": {
                            "toolCalls": true,
                            "imageInput": true,
                            "reasoning": true,
                            "samplingParameters": false
                        }
                    }]
                }
            }),
        )
        .unwrap();
    suite
        .upsert_record(
            "model",
            "conn:conn-local:chat_completions:qwen3.8-flash-next-iq3_s",
            &json!({
                "id": "conn:conn-local:chat_completions:qwen3.8-flash-next-iq3_s",
                "display_name": "qwen3.8-flash-next-iq3_s",
                "provider": "openai-compatible",
                "model_name": "qwen3.8-flash-next-iq3_s",
                "runtime": "remote",
                "source_json": serde_json::to_string(&json!({
                    "connectionID": "conn-local",
                    "catalogKey": "chat_completions:qwen3.8-flash-next-iq3_s",
                    "endpointID": "conn-local",
                    "endpointName": "local",
                    "baseURL": "http://192.168.31.18:8081/v1",
                    "endpointEnabled": true,
                    "modelEnabled": true,
                    "wireProtocol": "chat_completions",
                    "executionCapabilities": {
                        "toolCalls": true,
                        "imageInput": false,
                        "reasoning": false,
                        "samplingParameters": true
                    }
                })).unwrap(),
                "parameters_json": "{\"maxContextLength\":262144}",
                "selected": true,
                "enabled": true,
                "revision": 1,
                "created_at_ms": 1000,
                "updated_at_ms": 1000,
                "deleted_at_ms": null
            }),
        )
        .unwrap();

    let listed = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    let prof = &listed["items"][0];
    let src: Value = serde_json::from_str(prof["source_json"].as_str().unwrap()).unwrap();
    assert_eq!(src["executionCapabilities"]["reasoning"], true);
    assert_eq!(src["executionCapabilities"]["imageInput"], true);
    assert_eq!(src["reasoning"]["control"], "effort");
    assert_eq!(
        src["reasoning"]["efforts"],
        json!(["none", "low", "medium", "high"])
    );
    let params: Value = serde_json::from_str(prof["parameters_json"].as_str().unwrap()).unwrap();
    assert_eq!(params["maxOutputTokens"], 16384);
}

#[test]
fn real_scenario_model_connection_full_lifecycle_reasoning_discovery_override_clear_delete() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    // Isolate from developer host ~/.nola/config.json so list_connections starts clean
    crate::config::save_applied_config(&store, &crate::config::AppliedConfig::default()).unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    // 1. Create account & connection
    let acct = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_account",
                "input": {
                    "id": "acct-lifecycle",
                    "display_name": "Local Llama",
                    "source": "manual",
                    "credential_ref": "account:local-llama",
                    "state": "ready"
                }
            }
        }));
    assert_eq!(acct["ok"], true);

    let saved_conn = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_connection",
                "input": {
                    "id": "conn-lifecycle",
                    "display_name": "Local Llama Server",
                    "base_url": "http://127.0.0.1:8081/v1",
                    "protocols": ["chat_completions"],
                    "account_id": "acct-lifecycle",
                    "source": "manual",
                    "enabled": true
                }
            }
        }));
    assert_eq!(saved_conn["document"]["connection"]["id"], "conn-lifecycle");

    // 2. Refresh catalog WITHOUT reasoning (reasoning=false, reasoning_levels=[])
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "refresh_connection_catalog",
                "connection_id": "conn-lifecycle",
                "observed_at_ms": 1_000_000i64,
                "models": [{
                    "model_id": "qwen3-32b-local",
                    "display_name": "Qwen3 32B Local",
                    "protocol": "chat_completions",
                    "context_window": 131072,
                    "output_limit": 8192,
                    "reasoning_levels": [],
                    "execution_capabilities": {
                        "toolCalls": true,
                        "imageInput": false,
                        "reasoning": false,
                        "samplingParameters": true
                    }
                }]
            }
        }));

    // 3. Enable model via configure_connection_models
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "configure_connection_models",
                "connection_id": "conn-lifecycle",
                "updated_at_ms": 1_000_001i64,
                "enabled_model_ids": ["chat_completions:qwen3-32b-local"],
                "selected_model_id": "chat_completions:qwen3-32b-local"
            }
        }));

    // 4. Verify list_profiles has NO reasoning control initially
    let list_initial = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    let p_init = &list_initial["profiles"][0];
    let src_init: Value = serde_json::from_str(p_init["source_json"].as_str().unwrap()).unwrap();
    assert_eq!(src_init["executionCapabilities"]["reasoning"], false);
    assert!(src_init.get("reasoning").is_none_or(Value::is_null));

    // 5. Refresh catalog with `/props` reasoning levels ["none","low","medium","high"] WITHOUT re-enabling!
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "refresh_connection_catalog",
                "connection_id": "conn-lifecycle",
                "observed_at_ms": 2_000_000i64,
                "models": [{
                    "model_id": "qwen3-32b-local",
                    "display_name": "Qwen3 32B Local",
                    "protocol": "chat_completions",
                    "context_window": 131072,
                    "output_limit": 16384,
                    "reasoning_levels": ["none", "low", "medium", "high"],
                    "execution_capabilities": {
                        "toolCalls": true,
                        "imageInput": true,
                        "reasoning": true,
                        "samplingParameters": false
                    }
                }]
            }
        }));

    // 6. Verify list_profiles IMMEDIATELY exposes reasoning effort control!
    let list_after_refresh = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    let src_refreshed: Value = serde_json::from_str(
        list_after_refresh["profiles"][0]["source_json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(src_refreshed["executionCapabilities"]["reasoning"], true);
    assert_eq!(src_refreshed["reasoning"]["control"], "effort");
    assert_eq!(
        src_refreshed["reasoning"]["efforts"],
        json!(["none", "low", "medium", "high"])
    );

    // 7. set_connection_capability_override toggling reasoning=false -> list_profiles removes reasoning!
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "set_connection_capability_override",
                "connection_id": "conn-lifecycle",
                "model_id": "qwen3-32b-local",
                "protocol": "chat_completions",
                "updated_at_ms": 3_000_000i64,
                "capabilities": {
                    "toolCalls": true,
                    "imageInput": true,
                    "reasoning": false,
                    "samplingParameters": false
                }
            }
        }));
    let list_disabled_r = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    let src_disabled: Value = serde_json::from_str(
        list_disabled_r["profiles"][0]["source_json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(src_disabled["executionCapabilities"]["reasoning"], false);
    assert!(
        src_disabled.get("reasoning").is_none_or(Value::is_null),
        "toggling reasoning override to false must remove reasoning object: {src_disabled}"
    );

    // 8. set_connection_capability_override toggling reasoning=true -> list_profiles restores reasoning!
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "set_connection_capability_override",
                "connection_id": "conn-lifecycle",
                "model_id": "qwen3-32b-local",
                "protocol": "chat_completions",
                "updated_at_ms": 4_000_000i64,
                "capabilities": {
                    "toolCalls": true,
                    "imageInput": true,
                    "reasoning": true,
                    "samplingParameters": false
                }
            }
        }));
    let list_restored_r = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    let src_restored: Value = serde_json::from_str(
        list_restored_r["profiles"][0]["source_json"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(src_restored["executionCapabilities"]["reasoning"], true);
    assert_eq!(src_restored["reasoning"]["control"], "effort");
    assert_eq!(
        src_restored["reasoning"]["efforts"],
        json!(["none", "low", "medium", "high"])
    );

    // 9. save_connection with clear_catalog=true clears stale catalog & capability_assessments
    let cleared = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_connection",
                "clear_catalog": true,
                "input": {
                    "id": "conn-lifecycle",
                    "display_name": "New Endpoint",
                    "base_url": "https://new-gateway.example.invalid/v1",
                    "protocols": ["chat_completions"],
                    "account_id": "acct-lifecycle",
                    "source": "manual",
                    "enabled": true
                }
            }
        }));
    assert!(cleared["document"]["catalog"].is_null());
    assert!(cleared["document"]["capability_assessments"]
        .as_array()
        .is_none_or(|a| a.is_empty()));

    // 10. delete_connection removes connection + enabled profiles + unreferenced account cleanly
    let del = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "delete_connection",
                "id": "conn-lifecycle",
                "delete_account": true
            }
        }));
    assert_eq!(del["deleted"], true);
    assert_eq!(del["removed_profiles"], 1);
    assert_eq!(del["deleted_account_id"], "acct-lifecycle");

    let conns_after = ok(&store, &suite, "model", &json!({"command": {"type": "list_connections"}}));
    assert!(conns_after["connections"].as_array().unwrap().is_empty());
    let profs_after = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    assert!(profs_after["profiles"].as_array().unwrap().is_empty());
    let accts_after = ok(&store, &suite, "model", &json!({"command": {"type": "list_accounts"}}));
    assert!(accts_after["accounts"].as_array().unwrap().is_empty());
}

#[test]
fn real_scenario_500_model_openrouter_catalog_stress_test_latency_and_json_slimness() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::save_applied_config(&store, &crate::config::AppliedConfig::default()).unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_connection",
                "input": {
                    "id": "conn-or-500",
                    "display_name": "OpenRouter 500",
                    "base_url": "https://openrouter.ai/api/v1",
                    "protocols": ["chat_completions"],
                    "source": "manual",
                    "enabled": true
                }
            }
        }));

    // Build 500 unique models + 10 intentional duplicates to exercise dedup & throughput
    let mut models: Vec<Value> = (0..500)
        .map(|i| {
            json!({
                "model_id": format!("provider-{i:03}/model-{i:03}"),
                "display_name": format!("Provider {i} Model {i}"),
                "protocol": "chat_completions",
                "context_window": 128_000,
                "output_limit": 8_192,
                "modalities": ["text"],
                "reasoning_levels": if i % 5 == 0 { json!(["low", "medium", "high"]) } else { json!([]) },
                "execution_capabilities": {
                    "toolCalls": true,
                    "imageInput": i % 3 == 0,
                    "reasoning": i % 5 == 0,
                    "samplingParameters": true
                }
            })
        })
        .collect();
    for dup in 0..10 {
        models.push(models[dup].clone());
    }

    let start = std::time::Instant::now();
    let refreshed = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "refresh_connection_catalog",
                "connection_id": "conn-or-500",
                "models": models
            }
        }));
    let listed = ok(&store, &suite, "model", &json!({"command": {"type": "list_connections"}}));
    let elapsed = start.elapsed();

    assert!(
        elapsed < std::time::Duration::from_millis(1000),
        "500-model refresh + list_connections took {:?}, expected <1000ms",
        elapsed
    );
    assert_eq!(
        refreshed["document"]["catalog"]["models"]
            .as_array()
            .unwrap()
            .len(),
        500
    );

    let conn_snap = listed["connections"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["document"]["connection"]["id"] == "conn-or-500")
        .unwrap();
    assert!(conn_snap.get("catalog").is_none());
    assert!(conn_snap["document"]["connection"].get("catalog").is_none());
    assert_eq!(
        conn_snap["document"]["catalog"]["models"]
            .as_array()
            .unwrap()
            .len(),
        500
    );

    // Ensure no duplicate model keys bloated the list_connections JSON!
    let listed_json = serde_json::to_string(&listed).unwrap();
    assert_eq!(
        listed_json.matches("provider-499/model-499").count(),
        1,
        "list_connections must not duplicate catalog entries"
    );
}

#[test]
fn real_scenario_strict_two_mode_permission_enforcement_across_daemon_commands() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    let conv_id = "conv-perm-2mode";
    let _ = ok(&store, &suite, "create_conversation", &json!({"id": conv_id, "title": "Strict 2-Mode"}));

    // 1. set_conversation_permission accepts strictly "cautious" and "allow_all"
    let r_allow = ok(&store, &suite, "set_conversation_permission", &json!({"conversation_id": conv_id, "permission_profile": "allow_all"}));
    assert_eq!(r_allow["status"], "committed");
    assert_eq!(r_allow["permission_profile"], "allow_all");

    let r_ws_auto = ok(&store, &suite, "set_conversation_permission", &json!({"conversation_id": conv_id, "permission_profile": "workspace_auto"}));
    assert_eq!(r_ws_auto["status"], "committed");
    assert_eq!(r_ws_auto["permission_profile"], "workspace_auto");

    let r_cautious = ok(&store, &suite, "set_conversation_permission", &json!({"conversation_id": conv_id, "permission_profile": "cautious"}));
    assert_eq!(r_cautious["status"], "committed");
    assert_eq!(r_cautious["permission_profile"], "cautious");

    // Rejected non-canonical / removed modes (including accept_edits!)
    for bad in ["accept_edits", "accept-edits", "yolo", "auto", "ask", ""] {
        let err = dispatch_command(
            &store,
            &suite,
            "set_conversation_permission",
            &json!({"conversation_id": conv_id, "permission_profile": bad}),
        );
        assert!(
            err.is_err(),
            "set_conversation_permission must reject invalid mode '{bad}'"
        );
    }

    // 2. patch_conversation_configuration accepts cautious/allow_all/null and rejects accept_edits
    let p_ok = ok(&store, &suite, "patch_conversation_configuration", &json!({"conversation_id": conv_id, "permissionProfile": "allow_all"}));
    assert!(p_ok.is_object());
    let p_bad = dispatch_command(
        &store,
        &suite,
        "patch_conversation_configuration",
        &json!({"conversation_id": conv_id, "permissionProfile": "accept_edits"}),
    );
    assert!(
        p_bad.is_err(),
        "patch_conversation_configuration must reject 'accept_edits'"
    );
    let _ = ok(&store, &suite, "patch_conversation_configuration", &json!({"conversation_id": conv_id, "permissionProfile": Value::Null}));

    // 3. Stale/corrupted KV value `"accept_edits"` normalizes strictly to `"workspace_auto"` on read!
    store
        .set_kv(&format!("conv_perm:{conv_id}"), &json!("accept_edits"))
        .unwrap();
    let proj = ok(&store, &suite, "load_conversation_permission_projection_v1", &json!({"conversation_id": conv_id}));
    assert_eq!(proj["permission_profile"], "workspace_auto");

    // Delivery must respect both the admitted plan and the latest conversation setting.
    for (case, cfg_profile, stored_profile, expected_wire) in [
        ("compatible", "allow_all", Value::Null, "allow_all"),
        ("workspace_auto_plan", "workspace_auto", Value::Null, "workspace_auto"),
        ("revoked", "allow_all", json!("cautious"), "cautious"),
        ("tightened_ws", "allow_all", json!("workspace_auto"), "workspace_auto"),
        ("corrupt", "allow_all", json!("accept_edits"), "cautious"),
        ("narrow_plan", "cautious", json!("allow_all"), "cautious"),
        ("old_plan", "accept_edits", Value::Null, "workspace_auto"),
    ] {
        let run_id = format!("run-perm-{case}");
        let _ = ok(&store, &suite, "begin_assistant_turn", &json!({
                "input": {
                    "conversation_id": conv_id,
                    "core_config": {
                        "session_id": conv_id,
                        "model": "m1",
                        "permission_profile": cfg_profile
                    },
                    "submission": {"type": "user_input", "submission_id": run_id}
                }
            }));
        let reqs0 = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": run_id}}));
        let m0_id = reqs0["requests"][0]["request_id"]
            .as_str()
            .unwrap()
            .to_string();
        let _ = ok(&store, &suite, "reduce_and_accept_host_response", &json!({
                "input": {
                    "conversation_id": conv_id,
                    "run_id": run_id,
                    "response": {
                        "request_id": m0_id,
                        "payload": {
                            "type": "model_completed",
                            "items": [],
                            "tool_calls": [{"call_id": "tc1", "name": "read_file", "arguments": {"path": "a.txt"}}]
                        }
                    }
                }
            }));
        store.set_kv(&format!("conv_perm:{conv_id}"), &stored_profile).unwrap();
        let treqs = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": run_id}}));
        assert_eq!(treqs["requests"][0]["payload"]["type"], "execute_tool");
        assert_eq!(
            treqs["requests"][0]["payload"]["permission_profile"], expected_wire,
            "core_config.permission_profile={cfg_profile} must emit {expected_wire}"
        );
    }
}

#[test]
fn conversation_access_applies_at_model_and_device_delivery() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();
    let call = |cmd, args| ok(&store, &suite, cmd, &args);
    let set = |group, allowed| {
        call(
            "set_conversation_access",
            json!({"conversation_id":"draft", "group":group, "allowed":allowed}),
        )
    };
    set("memory", false);
    set("web", false);
    let projection = set("web", true);
    assert_eq!(projection["blocked"], json!(["memory"]));
    assert_eq!(projection["blocked_tools"], json!(["memory_search"]));
    assert!(projection["blocked_context_kinds"].as_array().unwrap().contains(&json!("session_memory")));
    assert_eq!(
        call(
            "get_conversation_access",
            json!({"conversation_id":"another"})
        )["blocked"],
        json!([])
    );
    store
        .set_kv("conversation_access_parent:expert", &json!("draft"))
        .unwrap();
    let system_settings = json!({"dataSourceOverrides":{"system:contacts": true},"dataSourceIds":["health:android"]});
    store.set_kv("conv_settings:draft", &json!(system_settings.to_string())).unwrap();
    assert_eq!(call("get_conversation_system_sources", json!({"conversation_id":"draft"}))["allowed"],
        json!(["system:contacts","health:android"]));
    assert_eq!(call("get_conversation_system_sources", json!({"conversation_id":"expert"}))["allowed"], json!([]));
    // Draft choices survive create, unrelated settings, retries, and legacy readers.
    let toggle = |owner: &str, source: &str, allowed| {
        call("set_conversation_system_source", json!({"conversation_id":owner,"source":source,"allowed":allowed}))
    };
    let saved = toggle("draft-health", "health:android", true);
    assert_eq!(saved["configuration_revision"], 2);
    assert_eq!(toggle("draft-health", "health:android", true), saved);
    let created = call("create_conversation", json!({"id":"draft-health","settings_json":{"titleHint":"keep","dataSourceIds":["other"]}}));
    assert_eq!(created["initial_configuration_revision"], saved["configuration_revision"]);
    assert_eq!(call("get_conversation_system_sources", json!({"conversation_id":"draft-health"})), saved);
    assert_eq!(toggle("draft-health", "health:android", false)["allowed"], json!([]));
    let stored: Value = serde_json::from_str(store.get_kv("conv_settings:draft-health").unwrap().unwrap().as_str().unwrap()).unwrap();
    assert_eq!(stored, json!({"titleHint":"keep","dataSourceIds":["other"]}));
    let denied = dispatch_command(&store, &suite, "set_conversation_system_source",
        &json!({"conversation_id":"expert","source":"system:health","allowed":true}));
    assert_eq!(denied.unwrap_err().0, "permission_denied");
    let prepare = |components: Value| {
        call(
            "context",
            json!({"command":{
            "type":"prepare_maintenance","source":{"conversation_id":"draft"},"input":{
                "components":components,"messages":[{"id":"user","role":"user","content":"hello"}]
            }}}),
        )
    };
    let source = json!({"kind":"platform_data","id":"source-test","content":"NOLA_SYNTHETIC_DATA"});
    let enabled = prepare(json!([source]));
    assert_eq!(
        enabled["output"]["messages"][0]["content"],
        "NOLA_SYNTHETIC_DATA"
    );
    assert_eq!(
        enabled["output"]["component_metrics"][0]["id"],
        "source-test"
    );
    assert_eq!(
        prepare(json!([]))["output"]["messages"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    // Re-evaluate the same Health component at each delivery, including revocation.
    for allowed in [false, true, false] {
        let projection = toggle("draft", "system:health", allowed);
        assert_eq!(projection["allowed"].as_array().unwrap().contains(&json!("system:health")), allowed);
        let mut request = json!({"payload":{"type":"model_stream","messages":[
            {"type":"message","role":"system","context_system_source":"system:health","content":"synthetic steps"},
            {"type":"message","role":"user","content":"follow up"}
        ]}});
        super::conversation_access::prepare_delivery(&mut request, &Default::default(), &store, "draft", true).unwrap();
        let messages = request["payload"]["messages"].as_array().unwrap();
        assert_eq!(messages.iter().any(|m| m["content"] == "synthetic steps"), allowed);
        assert_eq!(messages.last().unwrap()["content"], "follow up");
    }
    let conversation = "expert";
    let run = "access-run";
    call(
        "begin_assistant_turn",
        json!({"input":{"conversation_id":conversation,
        "core_config":{"session_id":conversation,"model":"m","permission_profile":"allow_all",
            "initial_items":[{"type":"message","role":"system","context_kind":"session_memory","content":"private"},
                {"type":"message","role":"system","context_system_source":"health:android","content":"private health"},
                {"type":"message","role":"system","context_source_id":"deleted","content":"stale"},
                {"type":"message","role":"system","content":"keep"}],
            "tools":[{"function":{"name":"memory_search"}},{"function":{"name":"web_search"}}]},
        "submission":{"type":"user_input","submission_id":run}}}),
    );
    let claim = || call("claim_committed_host_requests", json!({"run_id":run}));
    let initial = claim();
    let first = &initial["requests"][0];
    assert_eq!(
        first["payload"]["tools"],
        json!([{"function":{"name":"web_search"}}])
    );
    let model_messages = first["payload"]["messages"].as_array().unwrap();
    assert_eq!(model_messages.len(), 2);
    assert_eq!(model_messages[0]["content"], "keep");
    let wrong_owner = dispatch_command(&store, &suite, "reduce_and_accept_host_response",
        &json!({"run_id":run,"conversation_id":"another","response":{"request_id":first["request_id"],"payload":{"type":"cancelled"}}}));
    assert_eq!(wrong_owner.unwrap_err().0, "invalid_argument");
    // The model saw a valid tool. Its user revokes access before execution.
    set("web", false);
    call(
        "reduce_and_accept_host_response",
        json!({"run_id":run,"response":{"request_id":first["request_id"],
        "payload":{"type":"model_completed","items":[],"tool_calls":[{"call_id":"search-1","name":"web_search","arguments":{"query":"example"}}]}}}),
    );
    let follow = claim();
    assert_eq!(follow["requests"].as_array().unwrap().len(), 1);
    assert_eq!(follow["requests"][0]["payload"]["type"], "model_stream");
    assert_eq!(follow["requests"][0]["payload"]["tools"], json!([]));
    let result = follow["requests"][0]["payload"]["messages"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(result["call_id"], "search-1");
    assert_eq!(result["output"]["error"], "conversation_access_denied");
    assert_eq!(result["is_error"], true);
}

#[test]
fn real_scenario_multi_connection_model_isolation_and_shared_account_retention_on_delete() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    crate::config::save_applied_config(&store, &crate::config::AppliedConfig::default()).unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    // 1 shared account referenced by 2 connections
    let _ = ok(&store, &suite, "model", &json!({
            "command": {
                "type": "save_account",
                "input": {
                    "id": "acct-shared",
                    "display_name": "Shared Key",
                    "source": "manual",
                    "credential_ref": "account:shared",
                    "state": "ready"
                }
            }
        }));

    for (cid, model_id) in [("conn-a", "model-a"), ("conn-b", "model-b")] {
        let _ = ok(&store, &suite, "model", &json!({
                "command": {
                    "type": "save_connection",
                    "input": {
                        "id": cid,
                        "display_name": cid,
                        "base_url": format!("https://{cid}.example.invalid/v1"),
                        "protocols": ["chat_completions"],
                        "account_id": "acct-shared",
                        "source": "manual",
                        "enabled": true
                    }
                }
            }));
        let _ = ok(&store, &suite, "model", &json!({
                "command": {
                    "type": "refresh_connection_catalog",
                    "connection_id": cid,
                    "models": [{"model_id": model_id, "protocol": "chat_completions"}]
                }
            }));
        let _ = ok(&store, &suite, "model", &json!({
                "command": {
                    "type": "configure_connection_models",
                    "connection_id": cid,
                    "enabled_model_ids": [format!("chat_completions:{model_id}")]
                }
            }));
    }

    // Deleting conn-a removes conn-a + model-a, keeps conn-b + model-b AND retains acct-shared!
    let del_a = ok(&store, &suite, "model", &json!({"command": {"type": "delete_connection", "id": "conn-a", "delete_account": true}}));
    assert_eq!(del_a["removed_profiles"], 1);
    assert!(del_a["deleted_account_id"].is_null());

    let profs_mid = ok(&store, &suite, "model", &json!({"command": {"type": "list_profiles"}}));
    assert_eq!(profs_mid["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(profs_mid["profiles"][0]["model_name"], "model-b");

    let accts_mid = ok(&store, &suite, "model", &json!({"command": {"type": "list_accounts"}}));
    assert_eq!(accts_mid["accounts"].as_array().unwrap().len(), 1);

    // Deleting conn-b now deletes the unreferenced acct-shared cleanly!
    let del_b = ok(&store, &suite, "model", &json!({"command": {"type": "delete_connection", "id": "conn-b", "delete_account": true}}));
    assert_eq!(del_b["removed_profiles"], 1);
    assert_eq!(del_b["deleted_account_id"], "acct-shared");
}

#[test]
fn real_scenario_conversation_lifecycle_projection_and_cas_conflict() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    let conv_id = "conv-cas-proj";
    let _ = ok(&store, &suite, "create_conversation", &json!({"id": conv_id, "title": "CAS Test"}));

    // First permission change with expected_revision=1 succeeds -> revision=2
    let ok1 = ok(&store, &suite, "set_conversation_permission", &json!({
            "conversation_id": conv_id,
            "permission_profile": "allow_all",
            "expected_revision": 1
        }));
    assert_eq!(ok1["status"], "committed");
    assert_eq!(ok1["configuration_revision"], 2);

    // Stale expected_revision=1 returns structured conflict without overwriting!
    let conflict = ok(&store, &suite, "set_conversation_permission", &json!({
            "conversation_id": conv_id,
            "permission_profile": "cautious",
            "expected_revision": 1
        }));
    assert_eq!(conflict["status"], "conflict");
    assert_eq!(conflict["actual_revision"], 2);

    // Verify stored permission is still allow_all
    let perm = ok(&store, &suite, "load_conversation_permission_projection_v1", &json!({"conversation_id": conv_id}));
    assert_eq!(perm["permission_profile"], "allow_all");

    // Matching expected_revision=2 succeeds -> revision=3
    let ok2 = ok(&store, &suite, "set_conversation_permission", &json!({
            "conversation_id": conv_id,
            "permission_profile": "cautious",
            "expected_revision": 2
        }));
    assert_eq!(ok2["status"], "committed");
    assert_eq!(ok2["configuration_revision"], 3);
}

#[test]
fn real_scenario_agent_room_multi_expert_submission_routing_and_reconciliation() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    for (id, name, role, desc) in [
        (
            "exp-arch",
            "Architect",
            "architect",
            "System design specialist",
        ),
        (
            "exp-qa",
            "Tester",
            "qa",
            "Regression & integration test specialist",
        ),
    ] {
        let _ = room_ok(&store, &suite, &json!({
                "command": {
                    "type": "configure_agent",
                    "input": {"id": id, "name": name, "role": role, "description": desc}
                }
            }));
    }

    let _ = room_ok(&store, &suite, &json!({"command": {"type": "create_room", "input": {"id": "room-release", "name": "Release War Room"}}}));

    // Submit 3 tasks: #1 completed, #2 failed, #3 cancelled via cancel_pending
    let s1 = room_ok(&store, &suite, &json!({"command": {"type": "submit", "room_id": "room-release", "content": "Audit schema"}}))["submission_id"]
        .as_str()
        .unwrap()
        .to_string();
    let s2 = room_ok(&store, &suite, &json!({"command": {"type": "submit", "room_id": "room-release", "content": "Run stress suite"}}))["submission_id"]
        .as_str()
        .unwrap()
        .to_string();
    let s3 = room_ok(&store, &suite, &json!({"command": {"type": "submit", "room_id": "room-release", "content": "Pending low-priority item"}}))["submission_id"]
        .as_str()
        .unwrap()
        .to_string();

    let _ = room_ok(&store, &suite, &json!({"command": {"type": "select_recipient", "room_id": "room-release", "submission_id": s1, "recipient_id": "exp-arch"}}));
    let _ = room_ok(&store, &suite, &json!({"command": {"type": "prepare_execution", "room_id": "room-release", "submission_id": s1}}));
    let _ = room_ok(&store, &suite, &json!({"command": {"type": "claim_execution", "room_id": "room-release", "submission_id": s1}}));
    let _ = room_ok(&store, &suite, &json!({"command": {"type": "reconcile_execution", "submission_id": s1, "status": "completed"}}));

    let _ = room_ok(&store, &suite, &json!({"command": {"type": "select_recipient", "room_id": "room-release", "submission_id": s2, "recipient_id": "exp-qa"}}));
    let _ = room_ok(&store, &suite, &json!({"command": {"type": "claim_execution", "room_id": "room-release", "submission_id": s2}}));
    let _ = room_ok(&store, &suite, &json!({"command": {"type": "fail_submission", "submission_id": s2, "error": "timeout"}}));

    let cancelled = room_ok(&store, &suite, &json!({"command": {"type": "cancel_pending", "room_id": "room-release"}}));
    assert_eq!(cancelled["cancelled_count"], 1);

    let all_subs = room_ok(&store, &suite, &json!({"command": {"type": "submissions", "room_id": "room-release"}}));
    let arr = all_subs.as_array().unwrap();
    assert_eq!(arr.len(), 3);
    assert!(arr
        .iter()
        .any(|s| s["submission_id"] == s1 && s["status"] == "completed"));
    assert!(arr
        .iter()
        .any(|s| s["submission_id"] == s2 && s["status"] == "failed"));
    assert!(arr
        .iter()
        .any(|s| s["submission_id"] == s3 && s["status"] == "cancelled"));
}

#[test]
fn real_scenario_assistant_journal_multi_part_streaming_revision_diff_and_utf8_range_reads() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    let conv_id = "conv-j-utf8";
    let run_id = "run-j-utf8";
    let asst_id = "asst-j-utf8";
    let mut run_state = json!({
        "conversation_id": conv_id,
        "run_id": run_id,
        "assistant_message_id": asst_id,
        "session_id": conv_id,
        "created_at_ms": now_ms(),
        "journal_identity": journal_identity_value(&store, conv_id, run_id, asst_id),
        "journal_seq": 0u64,
        "sequence": 1u64,
        "status": "running"
    });

    // Publish reasoning:0 -> tool:c1 -> reasoning:1 -> text with CJK + emoji UTF-8 markdown
    let c1 = publish_journal_part(
        &store,
        &mut run_state,
        &format!("{asst_id}:reasoning:0"),
        0,
        "reasoning",
        json!({"state": "completed", "title": {"kind": "inline", "value": "Thinking"}}),
        &[("reasoning_summary", "分析需求中…".into())],
    );
    let _c2 = publish_journal_part(
        &store,
        &mut run_state,
        "tool:c1",
        1,
        "tool",
        json!({"tool_call_id": "c1", "capability_id": "read_file", "state": "completed"}),
        &[("tool_output_text", "Read spec.md".into())],
    );
    let _c3 = publish_journal_part(
        &store,
        &mut run_state,
        &format!("{asst_id}:reasoning:1"),
        2,
        "reasoning",
        json!({"state": "completed", "title": {"kind": "inline", "value": "Thinking"}}),
        &[("reasoning_summary", "汇总结果。".into())],
    );
    let utf8_markdown = "结论：架构升级完成🚀，所有检查项均通过✅。";
    let c4 = publish_journal_part(
        &store,
        &mut run_state,
        &format!("{asst_id}:text"),
        3,
        "text",
        json!({"visibility": "public", "is_final": true}),
        &[("markdown", utf8_markdown.into())],
    );

    run_state["status"] = json!("completed");
    let _seal = build_and_store_terminal_seal(&store, &run_state, &format!("{asst_id}:text"));

    // Open snapshot at latest cursor (c4) and diff against base cursor (c1)
    let snap_final = ok(&store, &suite, "open_assistant_journal_snapshot", &json!({"at": c4}));
    let changes = ok(&store, &suite, "read_assistant_journal_part_changes", &json!({"snapshot": snap_final, "base": c1}));
    assert!(
        changes["changes"].as_array().unwrap().len() >= 3,
        "diff from seq 1 -> seq 4 must include tool, reasoning:1, and text parts"
    );

    // Reassemble multi-byte UTF-8 text via small 9-byte range slices!
    let parts = ok(&store, &suite, "read_assistant_journal_parts", &json!({"snapshot": snap_final, "max_records": 32}));
    let text_part = parts["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["part_id"] == format!("{asst_id}:text"))
        .unwrap();

    let mut offset: u64 = 0;
    let mut reconstructed = String::new();
    loop {
        let r = ok(&store, &suite, "read_assistant_journal_range", &json!({
                "snapshot": snap_final,
                "part_id": text_part["part_id"],
                "content": text_part["bodies"][0],
                "offset_bytes": offset.to_string(),
                "limit_bytes": 9
            }));
        let chunk = r["text"].as_str().unwrap();
        reconstructed.push_str(chunk);
        if r["end_of_content"].as_bool().unwrap() {
            break;
        }
        offset += chunk.len() as u64;
    }
    assert_eq!(reconstructed, utf8_markdown);

    let seal = ok(&store, &suite, "local_assistant_run_terminal_seal", &json!({"conversation_id": conv_id, "run_id": run_id}));
    assert_eq!(seal["result"]["value"]["kind"], "answered");
}

#[test]
fn streaming_journal_storage_is_o1_bounded_roots_and_indexed_records() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    let conv_id = "conv-o1-journal";
    let run_id = "run-o1-journal";
    let asst_id = "asst-o1-journal";
    let mut run_state = json!({
        "conversation_id": conv_id,
        "run_id": run_id,
        "assistant_message_id": asst_id,
        "session_id": conv_id,
        "created_at_ms": now_ms(),
        "journal_identity": journal_identity_value(&store, conv_id, run_id, asst_id),
        "journal_seq": 0u64,
        "sequence": 1u64,
        "status": "running"
    });

    // Also populate an unrelated run to prove prefix-indexed reads isolate runs.
    store
        .put_module_record(
            "assistant_journal_part",
            "other-conv:other-run:other-part",
            &json!({"part_id": "other-part"}),
        )
        .unwrap();

    // Stream 50 incremental ticks into one reasoning part (simulating long thinking).
    let mut accumulated = String::new();
    let mut seen_roots: Vec<String> = Vec::new();
    for tick in 1..=50 {
        accumulated.push_str(&format!(
            "Step {tick}: analyzing low-rank residual structure.\n"
        ));
        let _ = publish_journal_part(
            &store,
            &mut run_state,
            &format!("{asst_id}:reasoning:0"),
            0,
            "reasoning",
            json!({
                "state": "running",
                "title": {"kind": "inline", "value": "Thinking"}
            }),
            &[("reasoning_summary", accumulated.clone())],
        );
        if let Some(part) = store
            .get_module_record::<Value>(
                "assistant_journal_part",
                &format!("{conv_id}:{run_id}:{asst_id}:reasoning:0"),
            )
            .unwrap()
        {
            if let Some(root) = part["bodies"][0]["content_root"].as_str() {
                if seen_roots.last().map(String::as_str) != Some(root) {
                    seen_roots.push(root.to_string());
                }
            }
        }
    }

    assert!(
        seen_roots.len() >= 10,
        "expected distinct content roots across 50 ticks"
    );
    let root_prefix = format!(
        "assistant_journal_content_by_root:{conv_id}:{run_id}:{asst_id}:reasoning:0:reasoning_summary:"
    );
    let surviving_live = seen_roots
        .iter()
        .filter(|r| {
            store
                .get_kv(&format!("{root_prefix}{r}"))
                .unwrap()
                .is_some()
        })
        .count();
    assert!(
        surviving_live <= 2 && surviving_live >= 1,
        "expected 1..=2 rolling KV snapshots during streaming, got {surviving_live}"
    );
    // Legacy O(N^2) monolithic journal_records KV blob must NOT be written for new runs.
    assert!(
        store
            .get_kv(&format!("journal_records:{conv_id}:{run_id}"))
            .unwrap()
            .is_none(),
        "new runs must use indexed assistant_journal_record rows, not monolithic KV array"
    );

    // Finalize the reasoning part.
    let final_cursor = publish_journal_part(
        &store,
        &mut run_state,
        &format!("{asst_id}:reasoning:0"),
        0,
        "reasoning",
        json!({
            "state": "completed",
            "title": {"kind": "inline", "value": "Thinking"}
        }),
        &[("reasoning_summary", accumulated.clone())],
    );

    // After finalization, only 1 root snapshot remains for the finalized field.
    let final_part = store
        .get_module_record::<Value>(
            "assistant_journal_part",
            &format!("{conv_id}:{run_id}:{asst_id}:reasoning:0"),
        )
        .unwrap()
        .unwrap();
    if let Some(root) = final_part["bodies"][0]["content_root"].as_str() {
        if !seen_roots.iter().any(|r| r == root) {
            seen_roots.push(root.to_string());
        }
    }
    let surviving_final = seen_roots
        .iter()
        .filter(|r| {
            store
                .get_kv(&format!("{root_prefix}{r}"))
                .unwrap()
                .is_some()
        })
        .count();
    assert_eq!(
        surviving_final, 1,
        "finalized part should retain only 1 root snapshot"
    );

    // Indexed reads return ONLY this run's part and full content.
    let snap = ok(&store, &suite, "open_assistant_journal_snapshot", &json!({"at": final_cursor}));
    let parts = ok(&store, &suite, "read_assistant_journal_parts", &json!({"snapshot": snap, "max_records": 32}));
    let arr = parts["parts"].as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["part_id"], format!("{asst_id}:reasoning:0"));

    // Indexed assistant_journal_record rows stay O(parts), not O(50 streaming ticks)!
    let indexed_records = store
        .list_module_records_with_prefix::<Value>(
            "assistant_journal_record",
            &format!("{conv_id}:{run_id}:"),
        )
        .unwrap();
    assert_eq!(
        indexed_records.len(),
        1,
        "finalized part must replace the interim live record so only 1 indexed record remains"
    );
    assert_eq!(indexed_records[0]["header"]["sequence"], "51");
}

#[test]
fn reasoning_part_seals_to_completed_immediately_when_text_delta_starts() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();
    let created = ok(&store, &suite, "create_conversation", &json!({"title": "Reasoning seal test"}));
    let conv_id = created["id"].as_str().unwrap().to_string();
    let _ = ok(&store, &suite, "begin_assistant_turn", &json!({
            "input": {
                "conversation_id": conv_id,
                "user_message_id": "u-seal-r",
                "assistant_message_id": "a-seal-r",
                "user_text": "hello",
                "core_config": {"session_id": "s-seal-r", "model": "qwen3"},
                "submission": {"type": "user_input", "submission_id": "run-seal-r"}
            }
        }));
    let claimed = ok(&store, &suite, "claim_committed_host_requests", &json!({"input": {"run_id": "run-seal-r", "worker_generation": "g1", "lease_owner": "o1", "claimed_at_ms": 1000, "lease_expires_at_ms": 2000}}));
    let req_id = claimed["requests"][0]["request_id"]
        .as_str()
        .unwrap()
        .to_string();
    let r_pid = claimed["requests"][0]["payload"]["reasoning_part_id"]
        .as_str()
        .unwrap()
        .to_string();
    let t_pid = claimed["requests"][0]["payload"]["text_part_id"]
        .as_str()
        .unwrap()
        .to_string();

    // 1. Streaming reasoning delta publishes state="running".
    let _ = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-seal-r", "response": {"request_id": req_id, "payload": {"type": "model_delta", "channel": "reasoning", "part_id": r_pid, "delta": "Step 1: analyze"}}}}));
    let r_live = store
        .get_module_record::<Value>(
            "assistant_journal_part",
            &format!("{conv_id}:run-seal-r:{r_pid}"),
        )
        .unwrap()
        .unwrap();
    assert_eq!(r_live["metadata"]["data"]["state"], "running");

    // 2. First body text delta MUST immediately seal reasoning to state="completed".
    let _ = ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {"conversation_id": conv_id, "run_id": "run-seal-r", "response": {"request_id": req_id, "payload": {"type": "model_delta", "channel": "text", "part_id": t_pid, "delta": "Here is the answer."}}}}));
    let r_after_text = store
        .get_module_record::<Value>(
            "assistant_journal_part",
            &format!("{conv_id}:run-seal-r:{r_pid}"),
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        r_after_text["metadata"]["data"]["state"], "completed",
        "reasoning part must transition to completed as soon as body text streaming begins"
    );

    ok(&store, &suite, "reduce_and_accept_host_response", &json!({"input": {
            "conversation_id": conv_id, "run_id": "run-seal-r",
            "response": {"request_id": req_id, "payload": {
                "type": "failed",
                "error": {"code": "invalid_input", "message": "Unsupported model parameter"}
            }}
        }}));
    let (messages, _) = crate::web_api::reconstruct_v2_messages(&store, &conv_id);
    let failed = messages.last().unwrap();
    assert_eq!(failed["id"], "a-seal-r");
    assert_eq!(failed["content"], "Here is the answer.");
    assert_eq!(failed["status"], "failed");
    assert_eq!(failed["error_code"], "invalid_input");
    assert_eq!(failed["error"], "Unsupported model parameter");
}

#[test]
fn editable_expert_prompt_tool_suite_and_subagent_delegation_roundtrip() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();

    // 1. Save an expert with editable systemPrompt, selected allowedTools, and subagentCallable=true via defaults.
    let saved = room_ok(&store, &suite, &json!({
            "command": {
                "type": "configure_agent",
                "input": {
                    "id": "exp-sec-1",
                    "name": "Security Pro",
                    "description": "Audits auth and SSRF",
                    "defaults": {
                        "systemPrompt": "Audit every SSRF and auth boundary with exact file:line citations.",
                        "allowedTools": ["read_file", "grep", "web_search"],
                        "subagentCallable": true
                    }
                }
            }
        }));
    assert_eq!(
        saved["expert"]["system_prompt"],
        "Audit every SSRF and auth boundary with exact file:line citations."
    );
    assert_eq!(
        saved["expert"]["allowed_tools"],
        json!(["read_file", "grep", "web_search"])
    );

    // 2. Capture parent mobile delegation config with a broader tool catalog.
    let _ = ok(&store, &suite, "capture_mobile_delegation_configuration", &json!({
            "config": {
                "session_id": "parent-exp-1",
                "tools": [
                    {"function": {"name": "read_file"}},
                    {"function": {"name": "grep"}},
                    {"function": {"name": "web_search"}},
                    {"function": {"name": "run_shell"}}
                ],
                "host_catalog": {"host_id": "ios-host-1"},
                "context_window": {"context_window_tokens": 128000, "reserved_output_tokens": 4096},
                "turn_identity": {}
            }
        }));

    let missing = dispatch_command(
        &store,
        &suite,
        "prepare_mobile_delegated_task",
        &json!({"input": {"request": {"conversation_id": "parent-exp-1", "payload": {
            "call_id": "missing-expert", "capability_id": "delegate_expert",
            "input": {"expert_id": "unavailable", "task": "Review the change"}
        }}}}),
    )
    .unwrap_err();
    assert_eq!(missing.0, "expert_unavailable");
    assert!(suite
        .list_records::<Value>("mobile_delegated_task")
        .unwrap()
        .is_empty());

    // 3. Delegate directly to the saved expert as a mobile subagent: verify prompt + scoped tools are materialized!
    let prepared = ok(&store, &suite, "prepare_mobile_delegated_task", &json!({
            "input": {
                "request": {
                    "conversation_id": "parent-exp-1",
                    "payload": {
                        "call_id": "call-exp-subagent-1",
                        "capability_id": "delegate_expert",
                        "input": {
                            "expert_name": "Security Pro",
                            "prompt": "Audit the web_fetch SSRF guard."
                        }
                    }
                },
                "now_ms": 2000
            }
        }));
    let task_id = prepared["prepared"]["task"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(prepared["prepared"]["task"]["expert_id"], "exp-sec-1");
    assert_eq!(prepared["prepared"]["task"]["expert_name"], "Security Pro");

    let child_cfg = ok(&store, &suite, "load_mobile_task_child_configuration", &json!({"task_id": task_id}));
    assert_eq!(
        child_cfg["expert_system_prompt"],
        "Audit every SSRF and auth boundary with exact file:line citations."
    );
    let scoped_tool_names: Vec<&str> = child_cfg["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t.pointer("/function/name").and_then(|v| v.as_str()))
        .collect();
    assert_eq!(scoped_tool_names, vec!["read_file", "grep", "web_search"]);

    // 4. load_conversation_task_projection_v1 surfaces the delegated expert task for the right sidebar tree.
    let proj = ok(&store, &suite, "load_conversation_task_projection_v1", &json!({"conversation_id": "parent-exp-1"}));
    let order = proj["task_projection"]["order"].as_array().unwrap();
    assert_eq!(order.len(), 1);
    let projected = &proj["task_projection"]["tasks"][&task_id];
    assert_eq!(projected["expert_name"], "Security Pro");
    assert_eq!(projected["expert_id"], "exp-sec-1");
    assert!(projected["lineage"]["child_session_id"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));
}

#[test]
fn p0_7_daemon_startup_reconciles_orphaned_runs_durable_tasks_and_emits_projections() {
    let store = Store::open_in_memory().unwrap();

    // Seed an orphaned current_run:* KV entry + exact_run_invocation from a dead process
    store
        .set_kv(
            "current_run:conv-orphan-1",
            &json!({
                "conversation_id": "conv-orphan-1",
                "run_id": "run-dead-1",
                "status": "running"
            }),
        )
        .unwrap();
    store
        .set_kv(
            "exact_run_invocation:conv-orphan-1:run-dead-1",
            &json!({
                "conversation_id": "conv-orphan-1",
                "run_id": "run-dead-1",
                "status": "running"
            }),
        )
        .unwrap();

    // Seed one stale running durable_task and one completed durable_task (must stay completed)
    store
        .put_module_record(
            "durable_task",
            "task-stale-1",
            &json!({
                "task_id": "task-stale-1",
                "role": "Coder",
                "session_id": "sub_task-stale-1",
                "parent_session_id": "conv-orphan-2",
                "status": "running",
                "cancelling": true,
                "output": "",
                "error": null,
                "steps": 2,
                "started_at_ms": 1000,
                "ended_at_ms": null
            }),
        )
        .unwrap();
    store
        .put_module_record(
            "durable_task",
            "task-done-1",
            &json!({
                "task_id": "task-done-1",
                "role": "Reviewer",
                "session_id": "sub_task-done-1",
                "status": "completed",
                "cancelling": false,
                "output": "ok",
                "error": null,
                "steps": 1,
                "started_at_ms": 500,
                "ended_at_ms": 600
            }),
        )
        .unwrap();

    let (runs, tasks) = reconcile_orphaned_runs_on_startup(&store);
    assert_eq!(runs, 1);
    assert_eq!(tasks, 1);

    // Active run marker must be cleared
    assert!(lookup_active_run(&store, "conv-orphan-1").is_none());
    let inv = store
        .get_kv("exact_run_invocation:conv-orphan-1:run-dead-1")
        .unwrap()
        .unwrap();
    assert_eq!(inv["status"], "interrupted");
    assert!(inv["ended_at_ms"].is_i64());

    // Running durable_task must transition to interrupted; completed task untouched
    let stale_after: Value = store
        .get_module_record("durable_task", "task-stale-1")
        .unwrap()
        .unwrap();
    assert_eq!(stale_after["status"], "interrupted");
    assert_eq!(stale_after["cancelling"], false);
    assert!(stale_after["ended_at_ms"].is_i64());
    assert!(stale_after["error"].as_str().is_some());

    let done_after: Value = store
        .get_module_record("durable_task", "task-done-1")
        .unwrap()
        .unwrap();
    assert_eq!(done_after["status"], "completed");

    // Projection events emitted for affected conversations and global conversations scope
    assert!(
        latest_projection_sequence(
            &store,
            &Store::conversation_projection_scope("conv-orphan-1")
        ) > 0
    );
    assert!(
        latest_projection_sequence(
            &store,
            &Store::conversation_projection_scope("conv-orphan-2")
        ) > 0
    );
    assert!(latest_projection_sequence(&store, "__proj__:__conversations__") > 0);

    // Second sweep is idempotent (0 further changes)
    let (runs2, tasks2) = reconcile_orphaned_runs_on_startup(&store);
    assert_eq!((runs2, tasks2), (0, 0));
    // A model stream which may already have reached its provider stays inspectable
    // across repeated sweeps, without issuing the effect again to the same worker.
    let suite = ModulesSuite::new(store.clone(), std::env::temp_dir(), None);
    let call = |name, args| ok(&store, &suite, name, &args);
    let conversation = "restart-pending-model";
    let run = "restart-issued";
    call("begin_assistant_turn", json!({"conversation_id":conversation,
        "core_config":{"model":"test"}, "submission":{"type":"user_input","submission_id":run}}));
    let claim = || call("claim_committed_host_requests", json!({"run_id":run}));
    assert_eq!(claim()["requests"].as_array().unwrap().len(), 1);
    let inspect = || call("inspect_unknown_effect_recovery", json!({"conversation_id":conversation,
        "expected_run_id":run, "assistant_message_id":format!("{run}:assistant")}));
    reconcile_orphaned_runs_on_startup(&store);
    let observed = inspect();
    assert_eq!(observed["retry_allowed"], false);
    assert_eq!(claim()["requests"], json!([]));
    reconcile_orphaned_runs_on_startup(&store);
    assert_eq!(inspect(), observed);
    let mut decision = observed;
    decision["choice"] = json!({"kind":"keep_unknown_blocked"});
    decision["resolution_id"] = json!("keep-unknown");
    assert_eq!(call("resolve_unknown_effect_recovery", decision)["outcome"], "unknown_preserved_blocked");
    assert!(inspect().is_null());
    #[cfg(unix)]
    {
        // Restarting a daemon cannot retire an independent Mac worker. Once the
        // worker dies, preserve its journal in the conversation exactly once.
        let mut process = std::process::Command::new("/bin/sleep").arg("60").spawn().unwrap();
        let mut owner = json!({"conversation_id":"mac-host-test","run_id":"worker",
            "assistant_message_id":"assistant","host_worker_pid":process.id(),"status":"running"});
        if let Some(start) = host_worker_birth(process.id()) {
            owner["host_worker_birth"] = json!(start + 1);
            assert_eq!(host_worker_alive(&owner), Some(false));
            owner["host_worker_birth"] = json!(start);
            assert_eq!(host_worker_alive(&owner), Some(true));
        }
        store.set_kv("current_run:mac-host-test", &owner).unwrap();
        store.set_kv("exact_run_invocation:mac-host-test:worker", &owner).unwrap();
        publish_journal_part(&store, &mut owner, "part1", 0, "text", json!({"is_final":false}),
            &[("markdown", "retained Mac reply".to_owned())]);
        publish_journal_part(&store, &mut owner, "tool:one", 1, "tool",
            json!({"tool_call_id":"one","capability_id":"read_file","state":"completed"}),
            &[("tool_output", json!({"value":{"summary":"ok"}}).to_string())]);
        assert_eq!(reconcile_orphaned_runs_on_startup(&store), (0, 0));
        assert_eq!(store.get_kv("exact_run_invocation:mac-host-test:worker").unwrap().unwrap()["status"], "running");
        process.kill().unwrap();
        process.wait().unwrap();
        assert_eq!(reconcile_orphaned_runs_on_startup(&store), (1, 0));
        assert_eq!(reconcile_orphaned_runs_on_startup(&store), (0, 0));
        let nola_store::EventPage::Events(events) = store.events_after("mac-host-test", 0, 10).unwrap() else {
            panic!("missing interrupted transcript")
        };
        assert_eq!(events.iter().filter(|e| e.kind == "chat_assistant").count(), 1);
        let reply = events.iter().find(|e| e.payload["content"] == "retained Mac reply").unwrap();
        assert_eq!(reply.payload["toolCalls"][0]["summary"], "ok");
        assert_eq!(reply.payload["toolCalls"][0]["is_error"], false);
    }

}

#[test]
fn sealed_mobile_deliveries_cannot_resume_or_interrupt_the_next_turn() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();
    let call = |command, args| ok(&store, &suite, command, &args);
    for terminal in ["incomplete", "failed", "cancelled", "waiting_permission"] {
        let conversation = format!("conv-{terminal}");
        let run = format!("old-{terminal}");
        let next = format!("next-{terminal}");
        let begin = |id: &str| {
            call(
                "begin_assistant_turn",
                json!({"conversation_id":conversation,
            "core_config":{"session_id":conversation,"model":"test","permission_profile":"allow_all",
                "permission_rules":{"rules":if terminal == "waiting_permission" {
                    json!([{"decision":"ask","tool":"read_file"}])
                } else {json!([])}}},
            "submission":{"type":"user_input","submission_id":id}}),
            )
        };
        begin(&run);
        let claim = || call("claim_committed_host_requests", json!({"run_id":run}));
        let model = claim()["requests"][0]["request_id"].clone();
        let receive = |id: &Value, payload: Value| {
            call(
                "reduce_and_accept_host_response",
                json!({"run_id":run,"response":{"request_id":id,"payload":payload}}),
            )
        };
        receive(
            &model,
            json!({"type":"model_completed","tool_calls":[
            {"call_id":"one","name":"read_file","arguments":{"path":"a"}},
            {"call_id":"two","name":"read_file","arguments":{"path":"b"}}]}),
        );
        let requests = claim()["requests"].as_array().unwrap().clone();
        assert_eq!(requests.len(), 2);
        if terminal == "waiting_permission" {
            assert_eq!(requests[0]["payload"]["type"], "request_permission");
            call(
                "reduce_and_commit_active_submission",
                json!({"run_id":run,"submission":{
                    "type":"interrupt","cancellation_id":"stop-while-waiting"
                }}),
            );
            assert_eq!(
                claim()["requests"],
                json!([]),
                "stop reissued a permission prompt"
            );
            assert!(lookup_active_run(&store, &conversation).is_none());
        } else {
            receive(&requests[0]["request_id"], json!({"type":terminal}));
        }
        let saved = store
            .get_kv(&format!("committed_run:{run}"))
            .unwrap()
            .unwrap();
        begin(&next);
        assert_eq!(
            claim()["requests"],
            json!([]),
            "{terminal} still delivered a tool"
        );
        let recovery = call(
            "recover_expired_run_deliveries",
            json!({
                "expected_run_id":run,"conversation_id":conversation,"interrupted_at_ms":i64::MAX
            }),
        );
        assert_eq!(recovery["recovered_count"], 0);
        receive(&requests[1]["request_id"], json!({"type":"completed"}));
        let stop = call(
            "reduce_and_commit_active_submission",
            json!({"run_id":run,
            "submission":{"type":"interrupt","cancellation_id":"late-stop"}}),
        );
        assert!(stop["control"]["active_turn_id"].is_null());
        assert_eq!(
            store
                .get_kv(&format!("committed_run:{run}"))
                .unwrap()
                .unwrap(),
            saved
        );
        assert_eq!(
            lookup_active_run(&store, &conversation).unwrap()["run_id"],
            next
        );
    }
}

#[test]
fn daemon_conversation_runtime_snapshot_returns_live_state() {
    let dir = std::env::temp_dir().join(format!("nola-rt-test-{}", nola_types::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.clone(), None);
    let conv_id = format!("conv-rt-{}", nola_types::new_id());
    let rt = crate::shared_conversation_runtime();
    let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    rt.begin_turn(&conv_id, "run-rt-1".into(), "gpt-5".into(), cancel);
    rt.apply_event(
        &conv_id,
        &nola_engine::AgentEvent::TextDelta {
            delta: "hello".into(),
        },
    );
    let patched = ok(&store, &suite, "conversation_control_patch", &json!({
            "conversation_id": conv_id,
            "draft_text": "draft from daemon",
            "plan_mode": true,
            "permission_profile": "allow_all",
            "projection_cursor": 9
        }));
    assert_eq!(patched["control"]["draft_text"], "draft from daemon");
    assert_eq!(patched["control"]["plan_mode"], true);
    assert_eq!(patched["control"]["permission_profile"], "allow_all");
    assert_eq!(patched["control"]["projection_cursor"], 9);

    let ctrl = ok(&store, &suite, "conversation_control_get", &json!({ "conversation_id": conv_id }));
    assert_eq!(ctrl["draft_text"], "draft from daemon");
    assert_eq!(ctrl["plan_mode"], true);

    let snap = ok(&store, &suite, "conversation_runtime_snapshot", &json!({ "conversation_id": conv_id }));
    assert_eq!(snap["schema_version"], 1);
    assert_eq!(snap["conversation_id"], conv_id);
    assert_eq!(snap["phase"], "running");
    assert_eq!(snap["active_run_id"], "run-rt-1");
    assert_eq!(snap["live_turn"]["text"], "hello");
    assert_eq!(snap["control"]["draft_text"], "draft from daemon");
    assert_eq!(snap["control"]["plan_mode"], true);
    rt.delete_conversation(&conv_id);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn rc6_rc8_orphan_reconcile_interrupt_clear_and_case_insensitive_edited_resend() {
    let TestAppEnv { dir, store, suite } = TestAppEnv::new();

    // RC-6a: reconcile_orphaned_runs_on_startup reconciles queued/pending/active exact_run_invocation
    store
        .set_kv(
            "exact_run_invocation:conv-q:run-q1",
            &json!({"run_id": "run-q1", "status": "queued"}),
        )
        .unwrap();
    store
        .set_kv(
            "exact_run_invocation:conv-p:run-p1",
            &json!({"run_id": "run-p1", "status": "pending"}),
        )
        .unwrap();
    let (reconciled, _) = reconcile_orphaned_runs_on_startup(&store);
    assert_eq!(reconciled, 2);
    assert_eq!(
        store
            .get_kv("exact_run_invocation:conv-q:run-q1")
            .unwrap()
            .unwrap()["status"],
        "interrupted"
    );
    assert_eq!(
        store
            .get_kv("exact_run_invocation:conv-p:run-p1")
            .unwrap()
            .unwrap()["status"],
        "interrupted"
    );

    // RC-6b: interrupt submission marks run status=cancelled and clears active_run
    let conv_int = "conv-int-clear";
    store
        .set_kv(
            &format!("current_run:{conv_int}"),
            &json!({"run_id": "run-int-2", "status": "running"}),
        )
        .unwrap();
    store
        .set_kv(
            "committed_run:run-int-2",
            &json!({
                "run_id": "run-int-2",
                "conversation_id": conv_int,
                "session_id": conv_int,
                "turn_id": "run-int-2",
                "assistant_message_id": "assistant-int-2",
                "assistant_text": "partial reply",
                "journal_reasoning_text": "partial reasoning",
                "completed_tools": [{"id":"finished-tool"}],
                "invocation_config_digest": "original",
                "status": "running",
                "turn_status": "running",
                "sequence": 1,
                "pending_permissions": [],
                "requests": []
            }),
        )
        .unwrap();
    let resp = ok(&store, &suite, "reduce_and_commit_active_submission", &json!({
            "input": {
                "conversation_id": conv_int,
                "run_id": "run-int-2",
                "expected_current_run_id": "run-int-2",
                "invocation_config_digest": "original",
                "submission": {"type": "interrupt", "cancellation_id": "c-2"}
            }
        }));
    assert_eq!(resp["control"]["turn_status"], "cancelled");
    assert!(resp["control"]["active_turn_id"].is_null());
    assert_eq!(
        store.get_kv("committed_run:run-int-2").unwrap().unwrap()["status"],
        "cancelled"
    );
    assert!(lookup_active_run(&store, conv_int).is_none());
    let nola_store::EventPage::Events(events) = store.events_after(conv_int, 0, 10).unwrap() else {
        panic!("Missing cancellation history");
    };
    let message = &events.iter().find(|e| e.kind == "assistant_message").unwrap().payload;
    assert_eq!(message["status"], "cancelled");
    assert_eq!(message["content"], "partial reply");
    assert_eq!(message["reasoning"], "partial reasoning");
    assert_eq!(message["toolCalls"][0]["id"], "finished-tool");

    // RC-8: prepare_edited_resend resolves session case-insensitively and falls back to Message boundary
    let sess = nola_types::Session {
        id: "CONV-UPPERCASE".into(),
        title: "Upper".into(),
        workspace_root: dir.path().display().to_string(),
        model_connection: None,
        model_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    store.upsert_session(&sess).unwrap();
    store
        .append_event(
            "CONV-UPPERCASE",
            "user_message",
            json!({"id": "msg-keep", "content": "first"}),
            100,
        )
        .unwrap();
    store
        .append_event(
            "CONV-UPPERCASE",
            "user_message",
            json!({"id": "msg-edit", "content": "second"}),
            100,
        )
        .unwrap();
    ok(&store, &suite, "prepare_edited_resend", &json!({
            "input": {
                "operation_id": "op-rc8",
                "source_conversation_id": "conv-uppercase",
                "source_message_id": "msg-edit",
                "edited_text": "second edited"
            }
        }));
    let remaining = store.read_event_range("CONV-UPPERCASE", 1, 10).unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].payload["id"], "msg-keep");
}

#[test]
fn default_skills_and_starter_experts_seed_once_with_nine_locales() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("nola.db")).unwrap();
    let suite = ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None);

    // 1. Fresh store exposes all 6 built-in default skills with valid UUIDs.
    let skills_res = ok(&store, &suite, "skill", &json!({"command": {"type": "list"}}));
    let skills = skills_res["skills"].as_array().unwrap();
    assert_eq!(skills.len(), 6, "expected 6 default built-in skills");
    for s in skills {
        assert_eq!(s["source"], "built_in");
        let id = s["id"].as_str().unwrap();
        assert_eq!(id.len(), 36);
        assert!(id.starts_with("22222222-2222-4222-8222-2222222222"));
        assert_eq!(s["enabled"], true);
    }

    // 2. Fresh agent directory seeds 4 starter experts once and never resurrects deleted ones.
    let dir_res = ok(&store, &suite, "agent_room", &json!({"command": {"type": "directory"}}));
    let agents = dir_res["agents"].as_array().unwrap();
    assert_eq!(agents.len(), 4, "expected 4 starter experts");
    let first_id = agents[0]["id"].as_str().unwrap().to_string();
    assert!(suite.delete_record("expert_peer", &first_id).unwrap());

    let dir_after_delete = ok(&store, &suite, "agent_room", &json!({"command": {"type": "directory"}}));
    assert_eq!(
        dir_after_delete["agents"].as_array().unwrap().len(),
        3,
        "deleted starter expert must never be resurrected"
    );

    // 3. Role templates cover all 9 supported Nola locales.
    let roles_res = ok(&store, &suite, "agent_room", &json!({"command": {"type": "role_templates"}}));
    let templates = roles_res["templates"].as_array().unwrap();
    assert_eq!(templates.len(), 7);
    for locale in ["zh-Hans", "zh-Hant", "en", "ja", "ko", "de", "es", "fr", "ru"] {
        for tpl in templates {
            assert!(
                tpl["name"][locale].as_str().is_some_and(|s| !s.is_empty()),
                "missing role template name for locale {locale}"
            );
            assert!(
                tpl["description"][locale]
                    .as_str()
                    .is_some_and(|s| !s.is_empty()),
                "missing role template description for locale {locale}"
            );
        }
    }
}

#[test]
fn github_skill_daemon_domain_actions_validate_and_enforce_policy_offline() {
    let TestAppEnv { dir, store, suite } = TestAppEnv::new();

    // 1. Empty query rejected
    let err = dispatch_command(
        &store,
        &suite,
        "skill",
        &json!({"command": {"type": "github_search", "query": "   "}}),
    )
    .unwrap_err();
    assert_eq!(err.0, "invalid_argument");

    // 2. Invalid sources & traversal rejected without hitting network
    for bad_cmd in [
        json!({"type": "github_install"}),
        json!({"type": "github_install", "source": "https://evil.example/a/b"}),
        json!({"type": "github_install", "source": "http://github.com/a/b"}),
        json!({"type": "github_install", "source": "acme/skills", "skill_path": "../x/SKILL.md"}),
        json!({"type": "github_install", "source": "acme/skills", "ref": "bad/ref"}),
    ] {
        let err = dispatch_command(&store, &suite, "skill", &json!({"command": bad_cmd}))
            .unwrap_err();
        assert!(
            matches!(err.0, "invalid_source" | "invalid_path" | "invalid_ref"),
            "unexpected error code {:?} for {:?}",
            err,
            bad_cmd
        );
    }

    // 3. Valid spec resolves cleanly with overrides
    let spec = nola_modules::resolve_github_skill_install_spec(
        "https://github.com/acme/nola-skills",
        Some("skills/audit"),
        Some("v2.0"),
        None,
        &dir.path().join(".nola/skills"),
    )
    .unwrap();
    assert_eq!(spec["repo"], "acme/nola-skills");
    assert_eq!(spec["branch"], "v2.0");
    assert_eq!(spec["skill_path"], "skills/audit/SKILL.md");
    assert_eq!(spec["name"], "audit");
    assert_eq!(
        spec["raw_url"],
        "https://raw.githubusercontent.com/acme/nola-skills/v2.0/skills/audit/SKILL.md"
    );

    // 4. network_policy = "deny" blocks both actions cleanly
    let mut cfg = crate::config::load_active_config(&store);
    cfg.network_policy = Some("deny".into());
    crate::config::save_applied_config(&store, &cfg).unwrap();

    let denied_search = dispatch_command(
        &store,
        &suite,
        "skill",
        &json!({"command": {"type": "github_search", "query": "audit", "limit": 5}}),
    )
    .unwrap_err();
    assert_eq!(denied_search.0, "network_denied");

    let denied_install = dispatch_command(
        &store,
        &suite,
        "skill",
        &json!({"command": {"type": "github_install", "source": "acme/nola-skills", "skill_path": "skills/audit", "ref": "main"}}),
    )
    .unwrap_err();
    assert_eq!(denied_install.0, "network_denied");
}

#[test]
fn batch1_daemon_and_run_journal_permission_decision_parity_allow_all_and_macos_grants() {
    let TestAppEnv { dir, store, suite } = TestAppEnv::new();
    let call = |command, args| ok(&store, &suite, command, &args);

    // 1. `daemon.rs` resolve_wait accepts `allow_conversation` as session-scoped grant (not denied!).
    let conv_wait = "conv-daemon-wait-parity";
    let interactions = crate::shared_conversation_runtime().interactions();
    let rx = interactions.register_approval(
        "wait-conv-1".into(),
        conv_wait.into(),
        "bash".into(),
        "cwd:/ws|command:cargo test".into(),
        "cautious".into(),
        json!({"command": "cargo test"}),
        now_ms() + 60_000,
    );
    let res = call(
        "respond_to_conversation_wait",
        json!({
            "conversation_id": conv_wait,
            "wait_id": "wait-conv-1",
            "decision": "allow_conversation"
        }),
    );
    assert_eq!(res["resolved"], true);
    assert_eq!(rx.try_recv().unwrap(), true);
    assert!(interactions.has_session_grant(conv_wait, "bash", "cwd:/ws|command:cargo test"));
    interactions.cancel_conversation(conv_wait, true);

    // 2. `upsert_permission_grant` normalizes macOS payloads into valid `DurablePermissionGrant`s.
    let mac_conv = "conv-mac-grant";
    let sess = nola_types::Session {
        id: mac_conv.into(),
        title: "Mac".into(),
        workspace_root: dir.path().display().to_string(),
        model_connection: None,
        model_id: None,
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    store.upsert_session(&sess).unwrap();
    call(
        "upsert_permission_grant",
        json!({
            "input": {
                "id": "mac-conversation-grant-1",
                "target": {"type": "conversation", "conversation_id": mac_conv},
                "capability_pattern": "bash",
                "resource_pattern": "cargo test",
                "decision": "allow",
                "created_at_ms": 1,
                "updated_at_ms": 1
            }
        }),
    );
    let active_grants = nola_engine::load_active_permission_grants(&store, mac_conv, dir.path());
    assert_eq!(active_grants.len(), 1);
    assert_eq!(active_grants[0].rule.tool_pattern, "bash");
    assert_eq!(active_grants[0].rule.resource_pattern.as_deref(), Some("cargo test"));

    // 3. `run_journal.rs` honors `allow_all` for capability `perm_domain`, respects explicit `deny`,
    //    and accepts `allow_session` / `allow_always` as session grants.
    let conv_allow = "conv-journal-allow-all";
    let run_allow = "run-journal-allow-all";
    call(
        "begin_assistant_turn",
        json!({
            "conversation_id": conv_allow,
            "core_config": {
                "session_id": conv_allow,
                "model": "test",
                "permission_profile": "allow_all",
                "host_catalog": {
                    "capabilities": [
                        {"id": "write_file", "permission_domain": "files_write"},
                        {"id": "delete_file", "permission_domain": "files_write"}
                    ]
                },
                "permission_rules": {
                    "rules": [{"tool": "delete_file", "decision": "deny"}]
                }
            },
            "submission": {"type": "user_input", "submission_id": run_allow}
        }),
    );
    let model_req = call("claim_committed_host_requests", json!({"run_id": run_allow}))["requests"][0]["request_id"].clone();
    call(
        "reduce_and_accept_host_response",
        json!({
            "run_id": run_allow,
            "response": {
                "request_id": model_req,
                "payload": {
                    "type": "model_completed",
                    "tool_calls": [
                        {"call_id": "c-write", "name": "write_file", "arguments": {"path": "a.txt"}},
                        {"call_id": "c-del", "name": "delete_file", "arguments": {"path": "b.txt"}}
                    ]
                }
            }
        }),
    );
    let next_reqs = call("claim_committed_host_requests", json!({"run_id": run_allow}))["requests"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(next_reqs.len(), 1, "write_file executes under allow_all; delete_file is denied");
    assert_eq!(next_reqs[0]["payload"]["type"], "execute_tool");
    assert_eq!(next_reqs[0]["payload"]["capability_id"], "write_file");

    // 4. `run_journal.rs` accepts `allow_session` and persists `conv_tool_grants`!
    let conv_sess = "conv-journal-allow-session";
    let run_sess = "run-journal-allow-session";
    call(
        "begin_assistant_turn",
        json!({
            "conversation_id": conv_sess,
            "core_config": {
                "session_id": conv_sess,
                "model": "test",
                "permission_profile": "cautious",
                "permission_rules": {"rules": [{"tool": "write_file", "decision": "ask"}]}
            },
            "submission": {"type": "user_input", "submission_id": run_sess}
        }),
    );
    let mreq = call("claim_committed_host_requests", json!({"run_id": run_sess}))["requests"][0]["request_id"].clone();
    call(
        "reduce_and_accept_host_response",
        json!({
            "run_id": run_sess,
            "response": {
                "request_id": mreq,
                "payload": {
                    "type": "model_completed",
                    "tool_calls": [{"call_id": "c1", "name": "write_file", "arguments": {"path": "notes.md"}}]
                }
            }
        }),
    );
    let perm_req = call("claim_committed_host_requests", json!({"run_id": run_sess}))["requests"][0].clone();
    assert_eq!(perm_req["payload"]["type"], "request_permission");
    call(
        "reduce_and_accept_host_response",
        json!({
            "run_id": run_sess,
            "response": {
                "request_id": perm_req["request_id"],
                "payload": {
                    "type": "permission_resolved",
                    "permission_request_id": perm_req["payload"]["permission_request_id"],
                    "resolution": {"decision": "allow_session", "grant": {"scope": "session"}}
                }
            }
        }),
    );
    let grants_kv = store
        .get_kv(&format!("conv_tool_grants:{conv_sess}"))
        .unwrap()
        .unwrap();
    assert!(grants_kv.get("write_file:notes.md").is_some());
}

#[test]
fn daemon_memory_sidecar_syncs_canonical_memory_meta_and_deletes_without_null_leak() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let suite = Arc::new(ModulesSuite::new(
        store.clone(),
        dir.path().to_path_buf(),
        None,
    ));

    // 1. Daemon memory.replace writes sensitivity/importance/confidence to canonical module_records("memory_meta", id)
    let saved = ok(
        &store,
        &suite,
        "memory",
        &json!({
            "command": {
                "type": "replace",
                "expected": [],
                "candidates": [{
                    "record": {
                        "id": "mem-daemon-v2",
                        "content": "My SSN must never be leaked",
                        "scope": "global",
                        "kind": "fact",
                        "confidence": 0.95,
                        "importance": 0.9,
                        "sensitivity": "sensitive"
                    }
                }]
            }
        }),
    );
    assert_eq!(saved.as_array().unwrap().len(), 1);

    // nola-modules / nola-engine recall reads canonical module_records("memory_meta", id)
    let v2 = nola_modules::load_memory_metadata(&store, "mem-daemon-v2");
    assert_eq!(v2.sensitivity, nola_modules::MemorySensitivity::Sensitive);
    assert!((v2.importance - 0.9).abs() < 0.01);
    assert!((v2.confidence - 0.95).abs() < 0.01);

    // web_api projection also sees daemon-updated sensitivity/importance/confidence
    let item = store
        .search_memory("SSN", None, 10)
        .unwrap()
        .into_iter()
        .find(|m| m.id == "mem-daemon-v2")
        .unwrap();
    let web_rec = crate::web_api::memory_item_to_record_with_store(&store, &item);
    assert_eq!(web_rec["sensitivity"], json!("sensitive"));
    assert!((web_rec["importance"].as_f64().unwrap() - 0.9).abs() < 0.01);
    assert!((web_rec["confidence"].as_f64().unwrap() - 0.95).abs() < 0.01);

    // 2. Updates to canonical module_records("memory_meta", id) are visible back through daemon memory.list
    crate::web_api::persist_memory_v2_metadata(
        &store,
        "mem-daemon-v2",
        "global",
        "preference",
        &json!({"importance": 0.25, "sensitivity": "normal"}),
    );
    let listed = ok(&store, &suite, "memory", &json!({"command": {"type": "list"}}));
    let listed_rec = &listed["records"][0]["record"];
    assert_eq!(listed_rec["sensitivity"], json!("normal"));
    assert!((listed_rec["importance"].as_f64().unwrap() - 0.25).abs() < 0.01);

    // 3. Removing the memory via daemon memory.replace deletes mem_meta:<id> and module_records("memory_meta", id) cleanly (no Value::Null leak!)
    let snapshot_before_delete = listed["records"].clone();
    let after_del = ok(
        &store,
        &suite,
        "memory",
        &json!({
            "command": {
                "type": "replace",
                "expected": snapshot_before_delete,
                "candidates": []
            }
        }),
    );
    assert!(after_del.as_array().unwrap().is_empty());
    assert!(
        store.get_kv("mem_meta:mem-daemon-v2").unwrap().is_none(),
        "mem_meta:<id> must be deleted, not overwritten with Value::Null"
    );
    assert!(
        store
            .get_module_record::<Value>("memory_meta", "mem-daemon-v2")
            .unwrap()
            .is_none()
    );
}

#[test]
fn daemon_control_state_converges_into_runtime_state_without_stale_conv_perm_shadowing() {
    let TestAppEnv { dir: _dir, store, suite } = TestAppEnv::new();
    let created = ok(&store, &suite, "create_conversation", &json!({"title": "Control Convergence"}));
    let conv_id = created["id"].as_str().unwrap().to_string();

    // 1. Legacy 2.0.0 DB with only `conv_perm:<id>` is honored via read-through fallback.
    store
        .set_kv(&format!("conv_perm:{conv_id}"), &json!("cautious"))
        .unwrap();
    let legacy_ctrl = crate::runtime_state::load_conversation_control_state(&store, &conv_id);
    assert_eq!(legacy_ctrl.permission_profile, "cautious");
    let proj_legacy = ok(
        &store,
        &suite,
        "load_conversation_permission_projection_v1",
        &json!({"conversation_id": conv_id}),
    );
    assert_eq!(proj_legacy["permission_profile"], "cautious");

    // 2. Daemon `set_conversation_permission` routes through `runtime_state::patch_conversation_control_state`.
    let _ = ok(
        &store,
        &suite,
        "set_conversation_permission",
        &json!({"conversation_id": conv_id, "permission_profile": "allow_all"}),
    );
    let after_set = crate::runtime_state::load_conversation_control_state(&store, &conv_id);
    assert_eq!(after_set.permission_profile, "allow_all");
    assert_eq!(
        store.get_kv(&format!("conv_perm:{conv_id}")).unwrap().unwrap(),
        json!("allow_all"),
        "existing conv_perm:<id> must be kept in sync so it never shadows"
    );

    // 3. Daemon `patch_conversation_configuration` updates canonical ConversationControlState fields atomically.
    let _ = ok(
        &store,
        &suite,
        "patch_conversation_configuration",
        &json!({
            "conversation_id": conv_id,
            "permission_profile": "cautious",
            "selected_model_id": "gpt-5.4",
            "reasoning_effort": "high",
            "plan_mode": true
        }),
    );
    let after_patch = crate::runtime_state::load_conversation_control_state(&store, &conv_id);
    assert_eq!(after_patch.permission_profile, "cautious");
    assert_eq!(after_patch.model_override.as_deref(), Some("gpt-5.4"));
    assert_eq!(after_patch.reasoning_effort.as_deref(), Some("high"));
    assert!(after_patch.plan_mode);

    // 4. Fresh conversation mutated via `conversation_control_patch` (no `conv_perm:<id>` key)
    //    is immediately visible to daemon `read_permission_state` and `prepare_delivery`.
    let created2 = ok(&store, &suite, "create_conversation", &json!({"title": "Canonical Control"}));
    let conv2 = created2["id"].as_str().unwrap().to_string();
    assert!(store.get_kv(&format!("conv_perm:{conv2}")).unwrap().is_none());
    let _ = ok(
        &store,
        &suite,
        "conversation_control_patch",
        &json!({"conversation_id": conv2, "permission_profile": "cautious"}),
    );
    let proj2 = ok(
        &store,
        &suite,
        "load_conversation_permission_projection_v1",
        &json!({"conversation_id": conv2}),
    );
    assert_eq!(
        proj2["permission_profile"], "cautious",
        "daemon read_permission_state must observe canonical runtime_state without conv_perm:<id>"
    );
    let mut req = json!({
        "payload": {
            "type": "execute_tool",
            "permission_profile": "allow_all"
        }
    });
    super::conversation_access::prepare_delivery(
        &mut req,
        &std::collections::BTreeSet::new(),
        &store,
        &conv2,
        false,
    )
    .unwrap();
    assert_eq!(
        req["payload"]["permission_profile"], "cautious",
        "prepare_delivery must enforce canonical runtime_state permission downgrade"
    );
}
