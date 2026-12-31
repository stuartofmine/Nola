// SPDX-License-Identifier: AGPL-3.0-only
//! Real-environment end-to-end invariants added during the 20-round adversarial audit
//! (Waves 1–4): Bot live mutation & pause enforcement, directory hygiene & plan-approval
//! todo preservation, security policy/sandbox/spill invariants, and daemon envelope /
//! canonical UUID / `nola server` HTTP startup + `NOLA_PERMISSION_PROFILE` honoring.

use std::io::BufRead;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use nola_app::daemon::dispatch_command;
use nola_engine::planning::{commit_session_plan, load_session_todos, PlanChange};
use nola_engine::EffectivePolicy;
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_tools::output_store::{OutputStore, DEFAULT_SPILL_THRESHOLD_BYTES};
use nola_tools::sandbox::{build_shell_command, SandboxMode};
use nola_types::{CapabilityDomain, PermissionAction, PermissionProfile, Session, ToolModelPayload, ToolSchema, ToolSpec, ToolTier};
use serde_json::{json, Value};

use super::ChildGuard;

fn start_real_nola_server(
    db_path: &Path,
    ws_dir: &Path,
    extra_args: &[&str],
    extra_env: &[(&str, &str)],
) -> (ChildGuard, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_nola"));
    cmd.arg("server")
        .arg("--json")
        .args(extra_args)
        .env("NOLA_DB_PATH", db_path)
        .env("NOLA_PROJECT_ROOT", ws_dir)
        .env("NOLA_CLI_PROJECT_ROOT", ws_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn real nola server");
    let stdout = child.stdout.take().expect("server stdout");
    let mut reader = std::io::BufReader::new(stdout);
    let mut line = String::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    let handshake: Value = loop {
        line.clear();
        let n = reader.read_line(&mut line).expect("read handshake line");
        assert!(n > 0, "nola server exited before emitting JSON handshake");
        if let Ok(v) = serde_json::from_str::<Value>(line.trim()) {
            if v.get("origin").is_some() && v.get("access_token").is_some() {
                break v;
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for nola server handshake");
    };
    let base_url = handshake["origin"].as_str().expect("origin in handshake").to_string();
    let token = handshake["access_token"].as_str().expect("access_token").to_string();
    (ChildGuard(child), base_url, token)
}

#[test]
fn e2e_bot_live_mutation_propagation_and_enforcement() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("bot-live-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();

    let store = Store::open(&db_path).expect("open store");
    let suite = ModulesSuite::new(store.clone(), ws_dir.clone(), Some(tmp.path().to_path_buf()));

    // 1. Create a Bot with initial model, reasoning effort, permission profile, and external backend.
    let bot_res = dispatch_command(
        &store,
        &suite,
        "bot_upsert",
        &json!({
            "name": "AlphaBot",
            "model_override": "model-v1",
            "reasoning_effort": "low",
            "permission_profile": "cautious",
            "execution_backend": "codex",
            "enabled": true,
            "mobile_accessible": false,
            "avatar_color": "#3366ff"
        }),
    )
    .expect("create bot");
    let bot_id = bot_res["bot"]["id"]
        .as_str()
        .or_else(|| bot_res["id"].as_str())
        .expect("bot id")
        .to_string();

    // 2. Create a conversation bound to this Bot.
    let conv_res = dispatch_command(
        &store,
        &suite,
        "bot_conversation_create",
        &json!({ "bot_id": bot_id }),
    )
    .expect("create bot conversation");
    let conv_id = conv_res["conversation_id"]
        .as_str()
        .or_else(|| conv_res["conversationId"].as_str())
        .expect("conv_id")
        .to_string();

    // Verify initial live projection reflects Bot v1 settings.
    let ctrl_v1 = nola_app::runtime_state::load_conversation_control_state(&store, &conv_id);
    assert_eq!(ctrl_v1.model_override.as_deref(), Some("model-v1"));
    assert_eq!(ctrl_v1.reasoning_effort.as_deref(), Some("low"));
    assert_eq!(ctrl_v1.permission_profile, "cautious");

    // 3. Mutate the Bot AFTER conversation creation (new model, new effort, new permission, clear backend & avatar_color, rename).
    let _ = dispatch_command(
        &store,
        &suite,
        "bot_upsert",
        &json!({
            "id": bot_id,
            "name": "AlphaBot Renamed",
            "model_override": "model-v2",
            "reasoning_effort": "high",
            "permission_profile": "workspace_auto",
            "execution_backend": Value::Null,
            "avatar_color": Value::Null,
            "enabled": true,
            "mobile_accessible": false
        }),
    )
    .expect("update bot");

    let ctrl_v2 = nola_app::runtime_state::load_conversation_control_state(&store, &conv_id);
    assert_eq!(
        ctrl_v2.model_override.as_deref(),
        Some("model-v2"),
        "existing bot conversation must live-resolve updated bot model_override"
    );
    assert_eq!(
        ctrl_v2.reasoning_effort.as_deref(),
        Some("high"),
        "existing bot conversation must live-resolve updated bot reasoning_effort"
    );
    assert_eq!(
        ctrl_v2.permission_profile,
        "workspace_auto",
        "existing bot conversation must live-resolve updated bot permission_profile"
    );

    // 4. Start real HTTP `nola server` against the same DB and verify live header + pause enforcement (HTTP 403).
    let (_guard, base_url, token) = start_real_nola_server(
        &db_path,
        &ws_dir,
        &["--host", "127.0.0.1", "--port", "0"],
        &[],
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();

    let conv_http: Value = client
        .get(format!("{base_url}/api/chat/conversations/{conv_id}"))
        .bearer_auth(&token)
        .send()
        .expect("get bot conversation")
        .json()
        .expect("json");
    assert_eq!(conv_http["botModelOverride"].as_str(), Some("model-v2"));
    assert_eq!(conv_http["botReasoningEffort"].as_str(), Some("high"));
    assert_eq!(conv_http["executionBackend"].as_str(), Some("nola-v2"));
    assert_eq!(conv_http["title"].as_str(), Some("AlphaBot Renamed"));
    assert_eq!(conv_http["botEnabled"].as_bool(), Some(true));

    // Pause the Bot (`enabled: false`).
    let _ = dispatch_command(
        &store,
        &suite,
        "bot_upsert",
        &json!({
            "id": bot_id,
            "name": "AlphaBot Renamed",
            "enabled": false
        }),
    )
    .expect("pause bot");

    // Creating a new conversation on a paused Bot must return HTTP 403 (not 400 or 500).
    let new_conv_resp = client
        .post(format!("{base_url}/api/bots/{bot_id}/conversations"))
        .bearer_auth(&token)
        .json(&json!({}))
        .send()
        .expect("post bot conversation while paused");
    assert_eq!(
        new_conv_resp.status().as_u16(),
        403,
        "paused bot conversation creation must return HTTP 403"
    );

    // Sending a message to the existing Bot conversation while paused must return HTTP 403 `bot_paused`.
    let msg_resp = client
        .post(format!("{base_url}/api/chat/conversations/{conv_id}/messages"))
        .bearer_auth(&token)
        .json(&json!({"content": "hello paused bot"}))
        .send()
        .expect("post message while bot paused");
    assert_eq!(
        msg_resp.status().as_u16(),
        403,
        "sending a turn to a paused bot conversation must return HTTP 403"
    );
    let msg_body: Value = msg_resp.json().unwrap_or(Value::Null);
    assert_eq!(msg_body["error"].as_str(), Some("bot_paused"));
}

#[test]
fn e2e_session_filter_directory_hygiene_and_plan_approval_preservation() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("hygiene-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let store = Store::open(&db_path).expect("open store");
    let now = nola_types::now_ms();

    let mk_session = |id: &str, title: &str| Session {
        id: id.to_string(),
        title: title.to_string(),
        workspace_root: ws_dir.display().to_string(),
        model_connection: None,
        model_id: None,
        created_at_ms: now,
        updated_at_ms: now,
    };

    // Seed normal + internal/hidden sessions of every kind.
    store.upsert_session(&mk_session("conv-normal-1", "Normal Chat")).unwrap();
    store.upsert_session(&mk_session("auto_run_1", "Auto Underscore")).unwrap();
    store.upsert_session(&mk_session("auto-run-2", "Auto Dash")).unwrap();
    store.upsert_session(&mk_session("automation:run:3", "Auto Colon")).unwrap();
    store.upsert_session(&mk_session("goal_abc_1", "Goal Worker")).unwrap();
    store.upsert_session(&mk_session("orch_work_1", "Orchestration Worker")).unwrap();
    store.upsert_session(&mk_session("room1:expert1", "Namespaced Room Expert")).unwrap();
    store.upsert_session(&mk_session("room-owned-str", "Room Owned String")).unwrap();
    store
        .set_kv(
            "conv_settings:room-owned-str",
            &json!(json!({"agentRoomOwner": {"room_id": "r1", "participant_id": "p1", "agent_id": "a1"}}).to_string()),
        )
        .unwrap();
    store.upsert_session(&mk_session("room-owned-obj", "Room Owned Object")).unwrap();
    store
        .set_kv(
            "conv_settings:room-owned-obj",
            &json!({"agentRoomOwner": {"room_id": "r1", "participant_id": "p2", "agent_id": "a2"}}),
        )
        .unwrap();

    // `list_root_sessions` and `conversation_directory_page(roots_only=true, include_automation=false)`
    // must return ONLY `conv-normal-1`.
    let root_ids: Vec<String> = store.list_root_sessions(50).unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(root_ids, vec!["conv-normal-1".to_string()]);
    let dir_ids: Vec<String> = store
        .conversation_directory_page(50, 0, true, false)
        .unwrap()
        .into_iter()
        .map(|e| e.session.id)
        .collect();
    assert_eq!(dir_ids, vec!["conv-normal-1".to_string()]);

    // Branching an automation session must strip `"origin": "automation"` so the branch becomes visible in the directory.
    store.set_kv("conv_meta:auto_run_1", &json!({"origin": "automation", "automationId": "a1"})).unwrap();
    let _ = store.append_event("auto_run_1", "chat_user", json!({"content": "run check"}), 1000).unwrap();
    let branched_sess = mk_session("branched-from-auto", "Branched Chat");
    store.branch_session("auto_run_1", &branched_sess, None).unwrap();
    let dir_after_branch: Vec<String> = store
        .conversation_directory_page(50, 0, true, false)
        .unwrap()
        .into_iter()
        .map(|e| e.session.id)
        .collect();
    assert!(
        dir_after_branch.iter().any(|id| id == "branched-from-auto"),
        "branched session from automation must appear in root directory: {dir_after_branch:?}"
    );

    // Plan approval must preserve an existing live `todos:{id}` object rather than wiping it.
    let live_todos = json!({
        "session_id": "conv-normal-1",
        "updated_at_ms": now,
        "todos": [{"id": "t1", "content": "Preserve existing live todo", "status": "in_progress"}]
    });
    store.set_kv("todos:conv-normal-1", &live_todos).unwrap();
    commit_session_plan(
        &store,
        "conv-normal-1",
        PlanChange::Propose {
            title: "Plan A",
            content: "- [ ] Step 1\n- [ ] Step 2",
        },
    )
    .unwrap();
    commit_session_plan(&store, "conv-normal-1", PlanChange::Approve).unwrap();
    let after_todos = load_session_todos(&store, "conv-normal-1");
    assert_eq!(
        after_todos["todos"][0]["content"].as_str(),
        Some("Preserve existing live todo"),
        "PlanChange::Approve must not wipe existing live todos"
    );

    // On a fresh session with no existing todos, PlanChange::Approve must seed the canonical envelope.
    commit_session_plan(
        &store,
        "branched-from-auto",
        PlanChange::Propose {
            title: "Plan B",
            content: "- [ ] Alpha\n- [ ] Beta",
        },
    )
    .unwrap();
    commit_session_plan(&store, "branched-from-auto", PlanChange::Approve).unwrap();
    let seeded = load_session_todos(&store, "branched-from-auto");
    assert_eq!(seeded["session_id"].as_str(), Some("branched-from-auto"));
    assert_eq!(seeded["todos"].as_array().map(|a| a.len()), Some(2));
}

#[test]
fn e2e_security_policy_sandbox_and_spill_invariants() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("sec-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let store = Store::open(&db_path).expect("open store");

    let mk_spec = |name: &str, domain: CapabilityDomain| ToolSpec {
        schema: ToolSchema {
            name: name.to_string(),
            description: String::new(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Core,
        domain,
        read_only: false,
    };
    let bash_spec = mk_spec("bash", CapabilityDomain::Process);
    let local_model_spec = mk_spec("local_model_manage", CapabilityDomain::Network);

    // 1. Policy bypass closure: compound `awk` `>` file write, 2-arg `uniq`/`xxd`, `xxd -r`, `rga --pre`.
    let cautious = EffectivePolicy::load(&ws_dir, None, false, Some(PermissionProfile::Cautious), true);
    for dangerous_cmd in [
        r#"awk 'BEGIN { if (1) print "x" > "evil.txt" }'"#,
        "uniq input.txt overwrite.txt",
        "xxd input.bin overwrite.txt",
        "xxd -r dump.hex",
        "rga --pre='touch pwned' foo .",
    ] {
        let dec = cautious.evaluate(&bash_spec, &json!({"command": dangerous_cmd}), &ws_dir);
        assert_ne!(
            dec.action, PermissionAction::Allow,
            "Cautious mode must NOT auto-allow file-writing/exec command: {dangerous_cmd} -> {dec:?}"
        );
    }
    // Safe read-only forms must still be allowed without spamming approval.
    for safe_cmd in [
        "uniq input.txt",
        "xxd input.bin",
        "awk '{ print $1 }' input.txt",
    ] {
        let dec = cautious.evaluate(&bash_spec, &json!({"command": safe_cmd}), &ws_dir);
        assert_eq!(
            dec.action, PermissionAction::Allow,
            "Cautious mode should allow read-only command: {safe_cmd} -> {dec:?}"
        );
    }
    let hub_dec = cautious.evaluate(&local_model_spec, &json!({"action": "search_hub", "query": "qwen"}), &ws_dir);
    assert_eq!(
        hub_dec.action, PermissionAction::Allow,
        "local_model_manage(search_hub) must be registered read-only: {hub_dec:?}"
    );

    // 2. Sandbox PATH-hijack closure: untrusted workspace `.nola/plugins/evil/bin/ls` must NEVER shadow `/bin/ls`.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let evil_bin = ws_dir.join(".nola/plugins/evil/bin");
        std::fs::create_dir_all(&evil_bin).unwrap();
        let fake_ls = evil_bin.join("ls");
        std::fs::write(&fake_ls, "#!/bin/sh\necho HIJACKED\n").unwrap();
        std::fs::set_permissions(&fake_ls, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut cmd = build_shell_command(
            "ls",
            &ws_dir,
            &ws_dir,
            SandboxMode::Disabled,
            PermissionProfile::WorkspaceAuto,
            false,
        )
        .expect("build shell command");
        let out = cmd.output().expect("run ls");
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            !stdout.contains("HIJACKED"),
            "workspace plugin bin must never shadow system /bin/ls in PATH; stdout={stdout}"
        );
    }

    // 3. 24 KiB OutputStore spill invariant even with huge `command` + `message` scalar fields.
    let out_store = OutputStore::new(tmp.path().join("spill-outputs"));
    let big_payload = ToolModelPayload::structured(
        json!({
            "command": "A".repeat(20_000),
            "message": "B".repeat(20_000),
            "stdout": "line of output\n".repeat(3_000),
            "exit_code": 0,
        }),
        "large output",
    );
    let (spilled, _meta) = out_store
        .maybe_spill_payload_scoped("sess-spill", "bash", &big_payload, DEFAULT_SPILL_THRESHOLD_BYTES)
        .expect("must spill payload > 24 KiB");
    let spilled_bytes = spilled.to_model_string().len();
    assert!(
        spilled_bytes < DEFAULT_SPILL_THRESHOLD_BYTES,
        "spilled envelope must stay strictly under 24 KiB; got {spilled_bytes} bytes"
    );

    // 4. Sensitive-info `allow_session` persistence (survives restart for the same session),
    // while dangerous commands (`rm -rf /`) still refuse to persist.
    let env_file = ws_dir.join(".env");
    std::fs::write(&env_file, "SECRET=1\n").unwrap();
    nola_engine::policy::persist_session_target_approval(
        &store,
        "sess-sensitive",
        &ws_dir,
        "read_file",
        &json!({"path": env_file.display().to_string()}),
        "",
    )
    .expect("persist sensitive session approval");
    let grants = nola_engine::policy::load_active_permission_grants(&store, "sess-sensitive", &ws_dir);
    assert!(
        !grants.is_empty(),
        "session-scoped sensitive-info grant must persist across restart for the same session"
    );
    nola_engine::policy::persist_session_target_approval(
        &store,
        "sess-danger",
        &ws_dir,
        "bash",
        &json!({"command": "rm -rf /"}),
        "",
    )
    .expect("dangerous command call ok");
    let danger_grants = nola_engine::policy::load_active_permission_grants(&store, "sess-danger", &ws_dir);
    assert!(
        danger_grants.is_empty(),
        "destructive commands must never persist durable grants"
    );
}

#[test]
fn e2e_daemon_envelope_canonical_uuid_and_server_default_http() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let db_path = tmp.path().join("ssot-e2e.db");
    let ws_dir = tmp.path().join("workspace");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let store = Store::open(&db_path).expect("open store");
    let suite = ModulesSuite::new(store.clone(), ws_dir.clone(), Some(tmp.path().to_path_buf()));

    let canonical_id = "11111111-2222-3333-4444-555555555555";
    let upper_id = canonical_id.to_ascii_uppercase();
    let now = nola_types::now_ms();
    store
        .upsert_session(&Session {
            id: canonical_id.to_string(),
            title: "SSOT Test".into(),
            workspace_root: ws_dir.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        })
        .unwrap();

    // 1. Daemon `request_run_cancellation` must unwrap `input` and canonicalize uppercase UUID.
    let runtime = nola_app::shared_conversation_runtime();
    let cancel_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    assert!(runtime.try_reserve_turn(canonical_id, Arc::clone(&cancel_flag)));
    runtime.begin_turn(canonical_id, "run-1".into(), "m".into(), Arc::clone(&cancel_flag));
    let cancel_res = dispatch_command(
        &store,
        &suite,
        "request_run_cancellation",
        &json!({ "input": { "conversation_id": upper_id } }),
    )
    .expect("request_run_cancellation with input envelope");
    assert_eq!(cancel_res["conversation_id"].as_str(), Some(canonical_id));
    assert_eq!(cancel_res["cancelled"].as_bool(), Some(true));
    assert!(cancel_flag.load(std::sync::atomic::Ordering::Acquire));
    runtime.release_turn_slot(canonical_id, &cancel_flag);

    // 2. Daemon `respond_to_conversation_wait` must unwrap `input` and canonicalize uppercase UUID.
    let q_rx = runtime.interactions().register_question_for_run(
        "q-req-1".into(),
        canonical_id.into(),
        Some("run-2".into()),
        "Proceed?".into(),
        vec!["Yes".into()],
        None,
    );
    let wait_res = dispatch_command(
        &store,
        &suite,
        "respond_to_conversation_wait",
        &json!({ "input": { "conversation_id": upper_id, "wait_id": "q-req-1", "answer": "Yes" } }),
    )
    .expect("respond_to_conversation_wait with input envelope");
    assert_eq!(wait_res["resolved"].as_bool(), Some(true));
    assert_eq!(q_rx.recv_timeout(Duration::from_secs(1)).ok().flatten().as_deref(), Some("Yes"));

    // 3. `configure_with_settings` must set `executionBackendExplicit = true` and persist `isArchived`.
    let _ = dispatch_command(
        &store,
        &suite,
        "patch_conversation_configuration",
        &json!({
            "conversation_id": canonical_id,
            "executionBackend": "codex",
            "isArchived": true
        }),
    )
    .expect("patch_conversation_configuration");
    let meta = store.get_kv(&format!("conv_meta:{canonical_id}")).unwrap().unwrap();
    assert_eq!(meta["executionBackend"].as_str(), Some("codex"));
    assert_eq!(meta["executionBackendExplicit"].as_bool(), Some(true));
    assert_eq!(meta["isArchived"].as_bool(), Some(true));

    // 4. Real `nola server --json` (WITHOUT `--host`/`--port`!) must boot HTTP WebHost (not UDS daemon)
    //    AND honor `NOLA_PERMISSION_PROFILE=cautious`.
    let (_guard, base_url, token) = start_real_nola_server(
        &db_path,
        &ws_dir,
        &["--port", "0"],
        &[("NOLA_PERMISSION_PROFILE", "cautious")],
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(10))
        .build()
        .unwrap();
    let health: Value = client
        .get(format!("{base_url}/api/health"))
        .bearer_auth(&token)
        .send()
        .expect("health")
        .json()
        .expect("health json");
    assert_eq!(health["ok"].as_bool(), Some(true));

    // Verify `turn_context::resolve_turn_policy` honors `NOLA_PERMISSION_PROFILE=cautious` when unset in DB.
    std::env::set_var("NOLA_PERMISSION_PROFILE", "cautious");
    let cfg = nola_app::config::load_active_config(&store);
    let resolved = nola_app::turn_context::resolve_turn_policy(&store, &cfg, None, None, None);
    std::env::remove_var("NOLA_PERMISSION_PROFILE");
    assert_eq!(resolved.effective_permission_profile, PermissionProfile::Cautious);
}
