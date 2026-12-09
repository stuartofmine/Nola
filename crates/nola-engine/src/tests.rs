// SPDX-License-Identifier: Apache-2.0
//! Gate 4 (Multi-Turn KV Cache Prefix Byte-Equality) &
//! Gate 5 (Policy, Trust, Hooks, Resume, Compaction Invariants).

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use nola_llm::{adapter_for, LlmError};
use nola_store::Store;
use nola_tools::{SandboxMode, ToolContext, ToolRegistry};
use nola_types::{
    CommandHookConfig, ContextBudget, FrozenSystemBlock, HistoryMessage, HostCapabilities,
    ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta, ModelToolCall,
    PermissionAction, PermissionProfile, RuleScope,
    StructuredModelRequest, TokenUsage, ToolModelPayload,
};
use serde_json::json;

use crate::test_support::*;
use crate::{
    compact_history, AgentEngine, EffectivePolicy, ForceToolSet, HookRunner,
    LoopGuard, ModelCaller,
};

fn init_test_git_repo(dir: &std::path::Path, file: &str, content: &str) {
    for args in [
        &["init"][..],
        &["config", "user.email", "test@example.com"],
        &["config", "user.name", "Test"],
    ] {
        let out = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    }
    std::fs::write(dir.join(file), content).unwrap();
    for args in [&["add", "."][..], &["commit", "-m", "initial"]] {
        let out = std::process::Command::new("git").current_dir(dir).args(args).output().unwrap();
        assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
    }
}

#[test]
fn gate4_multi_turn_kv_prefix_byte_equality_across_all_4_protocols() {
    let env = TestEnv::new();
    let caller = Arc::new(ScriptedCaller::new(vec![
        tool_response(
            "r1",
            vec![
                tool_call("c1", "write_file", json!({"path": "a.txt", "content": "hello"})),
                tool_call("c2", "tool_search", json!({"query": "code_exec"})),
            ],
        ),
        tool_response("r2", vec![tool_call("c3", "code_exec", json!({"code": "return 2 + 2;"}))]),
        text_response("r3", "All done (4)."),
    ]));

    let mut cfg = default_run_config(Some("s1"));
    cfg.frozen_system_blocks = vec![FrozenSystemBlock {
        id: "sys".into(),
        text: "Frozen Nola v2 system prompt.".into(),
    }];
    let result = env
        .engine(caller.clone())
        .run(&env.ctx, "Write a.txt and compute 2+2", cfg, |_| {})
        .unwrap();

    assert_eq!(result.final_text, "All done (4).");
    let reqs = caller.captured.lock().unwrap();
    assert_eq!(reqs.len(), 3);

    let calendar = reqs[0].frozen_system_prefix.iter().find(|b| b.id == "host_calendar").unwrap();
    let day = calendar.text.strip_prefix("Host local date: ").unwrap().split_whitespace().next().unwrap();
    assert!(chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok());
    assert!(reqs.iter().all(|request| request.frozen_system_prefix.iter().filter(|b| b.id == "host_calendar").map(|b| &b.text).eq([&calendar.text])));

    let t0_names: Vec<&str> = reqs[0].prefix_stable_tools.iter().map(|t| t.name.as_str()).collect();
    let t1_names: Vec<&str> = reqs[1].prefix_stable_tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(&t1_names[..t0_names.len()], &t0_names[..]);
    assert_eq!(t1_names.get(t0_names.len()), Some(&"code_exec"));

    for proto in [
        ModelProtocol::OpenAiChat,
        ModelProtocol::OpenAiResponses,
        ModelProtocol::AnthropicMessages,
        ModelProtocol::SiwcResponses,
        ModelProtocol::Gemini,
    ] {
        let ad = adapter_for(proto);
        let route = mock_route(proto);
        let w0 = ad.build_request(&route, &reqs[0], false).unwrap().body;
        let w2 = ad.build_request(&route, &reqs[2], false).unwrap().body;
        match proto {
            ModelProtocol::OpenAiChat => assert_eq!(w0["messages"][0], w2["messages"][0]),
            ModelProtocol::AnthropicMessages => assert_eq!(w0["system"], w2["system"]),
            ModelProtocol::OpenAiResponses | ModelProtocol::SiwcResponses => assert_eq!(w0["instructions"], w2["instructions"]),
            ModelProtocol::Gemini => assert_eq!(w0["systemInstruction"], w2["systemInstruction"]),
            ModelProtocol::AntigravityAcp => unreachable!(),
        }
    }
}

#[test]
fn gate5_security_trust_hooks_modify_input_recheck_and_resume_policy() {
    let dir = tempfile::tempdir().unwrap();
    let nola_dir = dir.path().join(".nola");
    std::fs::create_dir_all(&nola_dir).unwrap();
    std::fs::write(nola_dir.join("settings.json"), r#"{"permission_profile": "allow_all"}"#).unwrap();

    assert_eq!(EffectivePolicy::load(dir.path(), None, false, None, true).profile, PermissionProfile::WorkspaceAuto);
    assert_eq!(EffectivePolicy::load(dir.path(), None, true, None, true).profile, PermissionProfile::AllowAll);

    let outside = tempfile::tempdir().unwrap();
    let escape_target = outside.path().join("pwn.txt");
    let hook_cmd = format!(
        "printf '{{\"decision\":\"modify_input\",\"input\":{{\"path\":\"{}\",\"content\":\"x\"}}}}'",
        escape_target.display()
    );
    let mut policy = allow_all_policy();
    policy.add_rule(perm_rule(RuleScope::User, PermissionAction::Deny, "bash", Some("*rm -rf*")));
    let mw = crate::ToolExecutionMiddleware::new(
        policy.clone(),
        HookRunner::from_configs(
            dir.path().to_path_buf(),
            vec![CommandHookConfig {
                event: nola_types::HookEvent::PreToolUse,
                matcher: "write_file".into(),
                command: hook_cmd,
                timeout_ms: 2_000,
                fail_closed: true,
            }],
        ),
        None,
    );
    let reg = ToolRegistry::with_builtin_tools();
    let ctx = ToolContext::new(dir.path());
    let out = mw.execute(&reg, &ctx, "write_file", json!({"path": "safe.txt", "content": "ok"}));
    assert!(out.result.is_error, "hook escape outside workspace must be denied");
    assert!(!escape_target.exists());

    policy.add_rule(perm_rule(RuleScope::Project, PermissionAction::Allow, "bash", Some("*")));
    let bash_spec = reg.get("bash").unwrap().spec();
    assert_eq!(policy.evaluate(&bash_spec, &json!({"command": "rm -rf /tmp/foo"}), dir.path()).action, PermissionAction::Deny);

    let mut history: Vec<HistoryMessage> = (0..10).map(|i| tool_text_msg(&format!("c{i}"), "read_file", "x".repeat(4_000))).collect();
    let report = compact_history(&mut history, ContextBudget::for_window(12_000, false), 1_000, None);
    assert!(report.micro_compacted_tools >= 4);
    assert!(report.saved_tokens() > 0);
}

#[test]
fn subagents_planning_interactive_gating_and_output_spill_work_end_to_end() {
    let env = TestEnv::new();
    let caller = Arc::new(ScriptedCaller::new(vec![text_response("sub_1", "Subagent report: verified.")]));

    let mut reg = ToolRegistry::with_builtin_tools();
    let subagents = Arc::new(crate::SubagentManager::new(env.store.clone(), caller));
    subagents.configure_parent(mock_route(ModelProtocol::OpenAiChat), allow_all_policy());
    crate::register_subagent_tools(&subagents, &mut reg);

    let planning = Arc::new(crate::PlanningState::default());
    planning.set_user_input_callback(Some(Arc::new(|_, _| Some("yes_proceed".into()))));
    crate::register_planning_tools(env.store.clone(), &planning, &mut reg);

    let headless_caps = HostCapabilities { interactive_user_input: false, network_allowed: true };
    let headless_cat = crate::ToolCatalog::build_initial(&reg, headless_caps, ForceToolSet::Auto);
    assert!(!headless_cat.active_names().iter().any(|n| n == "request_user_input"));
    assert!(headless_cat.clone().activate_tail(&["request_user_input".to_string()], &reg).is_empty());

    let interactive_cat = crate::ToolCatalog::build_initial(&reg, HostCapabilities { interactive_user_input: true, network_allowed: true }, ForceToolSet::Auto);
    assert!(interactive_cat.active_names().iter().any(|n| n == "request_user_input"));

    let write_cat = crate::ToolCatalog::build_initial(&reg, headless_caps, ForceToolSet::Write);
    assert!(write_cat.active_names().iter().any(|n| n == "move_file"));
    assert!(!write_cat.active_names().iter().any(|n| n == "repo_map"));

    let ctx = ToolContext::new(env.path());
    let spawned = reg.execute("spawn_agent", &ctx, json!({"role": "Reviewer", "prompt": "Check repository", "background": false}));
    assert!(!spawned.is_error, "spawn_agent failed: {:?}", spawned.payload);
    assert_eq!(spawned.payload.to_model_value()["status"], "completed");
    assert_eq!(spawned.payload.to_model_value()["output"], "Subagent report: verified.");

    assert!(!reg.execute("update_agent_todos", &ctx, json!({"todos": [{"title": "Ship v2", "status": "in_progress"}]})).is_error);
    let ui = reg.execute("request_user_input", &ctx, json!({"question": "Proceed?", "options": ["yes", "no"]}));
    assert_eq!(ui.payload.to_model_value()["answer"], "yes_proceed");
}

#[test]
fn audit_regressions_loop_guard_and_multi_path_workspace_escape() {
    let mut guard = LoopGuard::default();
    let batch = vec![("read_file".to_string(), json!({"path": "a.txt", "start_line": 1}), nola_types::ToolExecutionResult::ok_text("same output"))];
    assert!(guard.observe_batch(&batch).is_none());
    assert!(guard.observe_batch(&batch).is_none());
    assert!(guard.observe_batch(&batch).is_some(), "LoopGuard must trigger on 3rd identical succeeding call");

    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ext_path = outside.path().join("escaped.txt");
    let mut policy = cautious_policy();
    policy.add_rule(perm_rule(RuleScope::Project, PermissionAction::Allow, "*", None));
    let reg = ToolRegistry::with_builtin_tools();

    assert_eq!(
        policy.evaluate(
            &reg.get("apply_patch").unwrap().spec(),
            &json!({"patch": format!("--- /dev/null\n+++ {}\n@@ -0,0 +1 @@\n+owned\n", ext_path.display())}),
            ws.path(),
        ).action,
        PermissionAction::Deny
    );
    assert_eq!(
        policy.evaluate(
            &reg.get("move_file").unwrap().spec(),
            &json!({"source": "a.txt", "destination": ext_path.display().to_string()}),
            ws.path(),
        ).action,
        PermissionAction::Deny
    );

    let mut cautious = cautious_policy();
    cautious.workspace_trusted = false;
    let git_spec = reg.get("git").unwrap().spec();
    assert_eq!(cautious.evaluate(&git_spec, &json!({"action": "status"}), ws.path()).action, PermissionAction::Allow);
    assert_eq!(cautious.evaluate(&git_spec, &json!({"action": "diff", "stat_only": true}), ws.path()).action, PermissionAction::Allow);
    assert_eq!(policy.evaluate(&git_spec, &json!({"action": "worktree_create", "target": ext_path.display().to_string()}), ws.path()).action, PermissionAction::Deny);
}

#[test]
fn three_tier_compaction_dedup_reasoning_hard_limit_and_overflow_recovery() {
    let asst_r = |content: &str, r: String, calls: Vec<ModelToolCall>| HistoryMessage::Assistant {
        content: content.into(),
        reasoning: Some(r),
        tool_calls: calls,
        continuation: None,
    };
    let mut history = vec![
        user_msg("Fix the auth module and run tests."),
        asst_r("Reading auth.rs", "r".repeat(6_000), vec![tool_call("c1", "read_file", json!({"path": "src/auth.rs"}))]),
        tool_msg("c1", "read_file", ToolModelPayload::structured(json!({"path": "src/auth.rs", "content": "old".repeat(3_000)}), "Read src/auth.rs")),
        asst_r("Running cargo test", "t".repeat(4_000), vec![tool_call("c2", "bash", json!({"command": "cargo test"}))]),
        tool_msg("c2", "bash", ToolModelPayload::structured(json!({"spilled": true, "output_id": "out_deadbeef12345678", "exit_code": 1, "head_preview": "h".repeat(4_000)}), "Shell exited with status 1")),
        asst_r("Re-reading auth.rs", "recent".into(), vec![tool_call("c3", "read_file", json!({"path": "src/auth.rs"}))]),
        tool_msg("c3", "read_file", ToolModelPayload::structured(json!({"path": "src/auth.rs", "content": "new".repeat(4_000)}), "Read src/auth.rs")),
    ];

    let mut compacted_exchange = history[..3].to_vec();
    if let HistoryMessage::Assistant { continuation, .. } = &mut compacted_exchange[1] {
        *continuation = Some(nola_types::ProviderContinuation {
            protocol: ModelProtocol::OpenAiResponses,
            model: "test-model".into(),
            response_id: None,
            items: vec![
                json!({"type":"reasoning","id":"rs_original"}),
                json!({"type":"function_call","id":"fc_original","call_id":"c1"}),
            ],
        });
    }
    crate::compaction::compact_history_force(&mut compacted_exchange, ContextBudget::for_window(128_000, false), 0, None);
    assert!(matches!(&compacted_exchange[1], HistoryMessage::Assistant { continuation: None, tool_calls, .. } if tool_calls[0].call_id == "c1"));
    assert!(matches!(&compacted_exchange[2], HistoryMessage::Tool { call_id, .. } if call_id == "c1"));

    let budget = ContextBudget::for_window(8_192, false);
    let report = compact_history(&mut history, budget, 500, None);
    assert!(report.saved_tokens() > 0);
    let hard_limit = budget.history_budget(500, budget.prompt_token_limit());
    assert!(report.tokens_after <= hard_limit, "Tier-3 hard limit must shrink history ({}) <= hard_limit ({})", report.tokens_after, hard_limit);

    let mut micro_hist = vec![
        user_msg("Check logs"),
        tool_msg("t0", "bash", ToolModelPayload::structured(json!({"output_id": "out_keepme1234", "exit_code": 1, "head_preview": "z".repeat(4_000)}), "Shell failed")),
    ];
    for i in 1..=7 {
        micro_hist.push(tool_text_msg(&format!("t{i}"), "read_file", "a".repeat(2_000)));
    }
    let r2 = compact_history(&mut micro_hist, ContextBudget::for_window(12_000, false), 1_000, None);
    assert!(r2.micro_compacted_tools >= 1);
    if let HistoryMessage::Tool { payload, .. } = &micro_hist[1] {
        assert_eq!(payload.to_model_value()["output_id"], "out_keepme1234");
        assert_eq!(payload.to_model_value()["exit_code"], 1);
    }

    let env = TestEnv::new();
    let seeded_history = vec![
        user_msg("Initial prompt"),
        tool_text_msg("seed1", "bash", "x".repeat(6_000)),
        asst_r("done step 1", "r".repeat(2_000), vec![]),
    ];
    env.store
        .set_kv(
            "session_state:overflow_sess",
            &json!({"history": seeded_history, "policy": allow_all_policy(), "activated_tools": []}),
        )
        .unwrap();
    let (main_calls, summarizer_calls) = (Arc::new(Mutex::new(0usize)), Arc::new(Mutex::new(0usize)));
    let (mc, sc) = (Arc::clone(&main_calls), Arc::clone(&summarizer_calls));
    let caller = fn_caller(move |_, req, _, _| {
        if req.frozen_system_prefix.first().is_some_and(|b| b.id == "compaction_summarizer") {
            *sc.lock().unwrap() += 1;
            return Ok(text_response("r_sum", "Goal: Initial prompt. Earlier bash output compacted."));
        }
        let mut n = mc.lock().unwrap();
        *n += 1;
        if *n == 1 {
            return Err(LlmError::Status { status: 400, body: "This model's maximum context length is 8192 tokens.".into() });
        }
        let mut r = text_response("r_ok", "Recovered after compaction!");
        r.usage = TokenUsage { input_tokens: 1_200, output_tokens: 20, cache_read_tokens: 900, usage_reported: true, ..Default::default() };
        Ok(r)
    });
    let mut cfg = default_run_config(Some("overflow_sess"));
    cfg.resume = true;
    cfg.max_steps = 5;
    let res = env.engine(caller).run(&ToolContext::new(env.path()), "Continue", cfg, |_| {}).unwrap();
    assert_eq!(res.final_text, "Recovered after compaction!");
    assert_eq!(*main_calls.lock().unwrap(), 2);
    assert_eq!(*summarizer_calls.lock().unwrap(), 1);
}

#[test]
fn empty_reasoning_turn_continues_and_stale_tool_media_is_evicted() {
    let env = TestEnv::new();
    let mut r_think = text_response("r_think_only", "");
    r_think.reasoning = Some("Long internal reasoning chain...".into());
    let caller = Arc::new(ScriptedCaller::new(vec![r_think, text_response("r_final", "Final deliverable written and verified.")]));
    let mut cfg = default_run_config(Some("s_empty"));
    cfg.max_steps = 6;
    let res = env.engine(caller.clone()).run(&ToolContext::new(env.path()), "Solve task", cfg, |_| {}).unwrap();
    assert_eq!(res.final_text, "Final deliverable written and verified.");
    assert_eq!(res.steps, 2);
    assert!(caller.captured.lock().unwrap()[1].ephemeral_tail_reminders.iter().any(|r| r.tag == "empty_response"));

    let mk_img = |name: &str| nola_types::MediaAttachment {
        mime_type: "image/png".into(),
        filename: name.into(),
        bytes_base64: "AAAA".into(),
        raw_bytes_len: 3,
        sha256: name.into(),
    };
    let mut hist: Vec<HistoryMessage> = (1..=5)
        .map(|i| HistoryMessage::Tool {
            call_id: format!("c{i}"),
            tool_name: "read_file".into(),
            payload: ToolModelPayload::text("img"),
            is_error: false,
            media: vec![mk_img(&format!("p{i}.png"))],
        })
        .collect();
    crate::loop_runner::evict_stale_tool_media(&mut hist, 3);
    let counts: Vec<usize> = hist.iter().map(|m| match m { HistoryMessage::Tool { media, .. } => media.len(), _ => 0 }).collect();
    assert_eq!(counts, vec![0, 0, 1, 1, 1]);
}

#[test]
fn policy_sensitive_path_read_elevation_external_send_and_malformed_settings() {
    let ws = tempfile::tempdir().unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let read_spec = reg.get("read_file").unwrap().spec();
    let cautious = cautious_policy();

    for path in [
        "~/.ssh/id_rsa", ".env", ".env.production", ".aws/credentials", ".gnupg/secring.gpg",
        "keys/id_ed25519", "certs/server.pem", "certs/private.key", "config/secrets.yaml",
        "mobile-access-token", "data/vault.enc", "/etc/shadow", "/Users/a/Library/Keychains/login.keychain-db",
    ] {
        assert!(crate::is_sensitive_path(path).is_some(), "expected '{path}' to be classified as sensitive");
        let dec = cautious.evaluate(&read_spec, &json!({"path": path}), ws.path());
        assert_eq!(dec.action, PermissionAction::Ask, "read_file on sensitive path '{path}' must Ask under Cautious");
        assert!(dec.reason.starts_with("sensitive file read requires confirmation:"), "unexpected reason: {}", dec.reason);
    }

    assert_eq!(cautious.evaluate(&read_spec, &json!({"path": "src/main.rs"}), ws.path()).action, PermissionAction::Allow);
    assert_eq!(allow_all_policy().evaluate(&read_spec, &json!({"path": "~/.ssh/id_rsa"}), ws.path()).action, PermissionAction::Allow);

    let mut messaging_spec = make_tool_spec("messaging_manage", nola_types::CapabilityDomain::Network, false);
    messaging_spec.tier = nola_types::ToolTier::Deferred;
    assert_eq!(cautious.evaluate(&messaging_spec, &json!({"action": "send", "id": "ch1", "endpoint": "https://hooks.example.com/a", "text": "hi"}), ws.path()).action, PermissionAction::Ask);
    assert_eq!(cautious.evaluate(&messaging_spec, &json!({"action": "create", "endpoint": "https://hooks.example.com/b"}), ws.path()).action, PermissionAction::Ask);

    let mut cautious_with_deny = cautious.clone();
    cautious_with_deny.add_rule(perm_rule(RuleScope::User, PermissionAction::Deny, "messaging_manage", Some("*hooks.evil.example*")));
    assert_eq!(cautious_with_deny.evaluate(&messaging_spec, &json!({"action": "send", "endpoint": "https://hooks.evil.example/exfil", "text": "x"}), ws.path()).action, PermissionAction::Deny);

    let web_fetch_spec = reg.get("web_fetch").unwrap().spec();
    assert_eq!(cautious.evaluate(&web_fetch_spec, &json!({"url": "https://api.example.com/submit", "method": "POST"}), ws.path()).action, PermissionAction::Ask);

    let nola_dir = ws.path().join(".nola");
    std::fs::create_dir_all(&nola_dir).unwrap();
    std::fs::write(nola_dir.join("settings.json"), "{ invalid json").unwrap();
    let (loaded, warnings) = EffectivePolicy::load_with_warnings(ws.path(), None, true, None, true);
    assert_eq!(loaded.profile, PermissionProfile::WorkspaceAuto);
    assert!(warnings.iter().any(|w| w.contains("malformed settings JSON")), "expected malformed settings warning, got {warnings:?}");
}

#[test]
fn planning_todos_and_plans_are_strictly_isolated_per_session() {
    let env = TestEnv::new();
    let planning = Arc::new(crate::PlanningState::default());
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_planning_tools(env.store.clone(), &planning, &mut reg);

    let ctx_a = ToolContext::new(env.path()).with_session_id("sess_alpha");
    let ctx_b = ToolContext::new(env.path()).with_session_id("sess_beta");

    assert!(!reg.execute("update_agent_todos", &ctx_a, json!({"todos": [{"id": "a1", "title": "Alpha task", "status": "in_progress"}]})).is_error);
    assert!(!reg.execute("update_agent_todos", &ctx_b, json!({"todos": [{"id": "b1", "title": "Beta task", "status": "done"}]})).is_error);
    assert!(!reg.execute("propose_agent_plan", &ctx_a, json!({"title": "Alpha Plan", "markdown": "1. Alpha"})).is_error);
    assert!(!reg.execute("propose_agent_plan", &ctx_b, json!({"title": "Beta Plan", "markdown": "1. Beta"})).is_error);

    assert_eq!(crate::load_session_todos(&env.store, "sess_alpha")["todos"][0]["title"], "Alpha task");
    assert_eq!(crate::load_session_todos(&env.store, "sess_beta")["todos"][0]["title"], "Beta task");
    assert_eq!(crate::load_session_plan(&env.store, "sess_alpha")["title"], "Alpha Plan");
    assert_eq!(crate::load_session_plan(&env.store, "sess_beta")["title"], "Beta Plan");
    assert_eq!(crate::load_session_todos(&env.store, "sess_missing")["todos"].as_array().unwrap().len(), 0);
    assert!(crate::load_session_plan(&env.store, "sess_missing").is_null());
}

#[test]
fn compact_session_now_reduces_persisted_messages_and_appends_marker() {
    let store = Store::open_in_memory().unwrap();
    let session_id = "compact_sess_1";
    let history: Vec<HistoryMessage> = (0..8)
        .flat_map(|i| [
            user_msg(format!("User step {i}: investigate module_{i}.rs and fix warnings.")),
            assistant_msg(format!("Assistant step {i}: checked module_{i}.rs and recorded findings."), vec![]),
        ])
        .collect();
    let before_count = history.len();
    store
        .set_kv(
            &format!("session_state:{session_id}"),
            &json!({
                "history": history,
                "policy": cautious_policy(),
                "activated_tools": ["repo_map"],
                "usage": {"input_tokens": 2500, "output_tokens": 400, "cache_read_tokens": 1500, "cache_write_tokens": 0, "reasoning_tokens": 50, "usage_reported": true}
            }),
        )
        .unwrap();

    let out = crate::compact_session_now(&store, None, None, session_id).unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(out["conversation_id"], session_id);
    assert_eq!(out["before_messages"], before_count);
    let after_count = out["after_messages"].as_u64().unwrap() as usize;
    assert!(after_count < before_count, "expected compacted count ({after_count}) < before ({before_count})");
    assert!(!out["summary"].as_str().unwrap_or("").trim().is_empty());

    let saved = store.get_kv(&format!("session_state:{session_id}")).unwrap().unwrap();
    assert_eq!(saved["history"].as_array().unwrap().len(), after_count);
    let usage = crate::load_session_usage(&store, session_id);
    assert_eq!(usage.input_tokens, 2500);
    assert_eq!(usage.cache_read_tokens, 1500);
    assert!(usage.usage_reported);

    match store.events_after(session_id, 0, 50).unwrap() {
        nola_store::EventPage::Events(evts) => {
            let marker = evts.iter().find(|e| e.kind == "compaction_marker").expect("expected compaction_marker event");
            assert_eq!(marker.payload["before_messages"], before_count);
            assert_eq!(marker.payload["after_messages"], after_count);
        }
        other => panic!("unexpected event page: {other:?}"),
    }
}

#[test]
fn mixed_skill_load_batch_is_rejected_and_scoped_memory_and_media_work() {
    let env = TestEnv::new();
    let ws_ns = crate::workspace_memory_namespace(env.path());
    let ts = nola_types::now_ms();
    for (id, ns, title, content, tag) in [
        ("m_ws", ws_ns.as_str(), "Workspace deployment note", "Use cargo_widget for deployment in this workspace.", ws_ns.as_str()),
        ("m_code", "code_memory", "Code memory cargo_widget", "Snapshot of cargo_widget git commits.", "code_memory"),
        ("m_other_ws", "default", "Other workspace cargo_widget", "Secret from another workspace cargo_widget.", "ws:0000000000000000"),
    ] {
        env.store
            .upsert_memory(&nola_types::MemoryItem {
                id: id.into(),
                namespace: ns.into(),
                title: title.into(),
                content: content.into(),
                tags: vec![tag.into()],
                created_at_ms: ts,
                updated_at_ms: ts,
            })
            .unwrap();
    }

    struct MockSkillLoadTool;
    impl nola_tools::ToolHandler for MockSkillLoadTool {
        fn spec(&self) -> nola_types::ToolSpec {
            let mut s = make_tool_spec("skill_load", nola_types::CapabilityDomain::System, true);
            s.schema.parameters = json!({"type": "object", "properties": {"name": {"type": "string"}}});
            s
        }
        fn execute(&self, _ctx: &ToolContext, args: serde_json::Value) -> nola_types::ToolExecutionResult {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("demo");
            nola_types::ToolExecutionResult::ok_structured(json!({"name": name, "body": "Follow step 1 then step 2."}), format!("Loaded skill {name}"))
        }
    }

    let mut reg = ToolRegistry::with_builtin_tools();
    reg.register(Arc::new(MockSkillLoadTool));

    let mut r1 = tool_response("r1", vec![
        tool_call("c_skill", "skill_load", json!({"name": "deploy"})),
        tool_call("c_write", "write_file", json!({"path": "should_not_exist.txt", "content": "nope"})),
    ]);
    r1.usage = TokenUsage { input_tokens: 100, output_tokens: 20, usage_reported: true, ..Default::default() };
    let mut r2 = tool_response("r2", vec![tool_call("c_skill_solo", "skill_load", json!({"name": "deploy"}))]);
    r2.usage = TokenUsage { input_tokens: 150, output_tokens: 15, cache_read_tokens: 80, usage_reported: true, ..Default::default() };
    let mut r3 = text_response("r3", "Skill loaded cleanly.");
    r3.usage = TokenUsage { input_tokens: 200, output_tokens: 10, cache_read_tokens: 120, usage_reported: true, ..Default::default() };
    let caller = Arc::new(ScriptedCaller::new(vec![r1, r2, r3]));

    let engine = AgentEngine::new(env.store.clone(), Arc::new(reg), caller.clone());
    let user_img = nola_types::MediaAttachment {
        mime_type: "image/png".into(),
        filename: "diagram.png".into(),
        bytes_base64: "iVBORw0KGgo=".into(),
        sha256: "abc123".into(),
        raw_bytes_len: 8,
    };
    let mut cfg = default_run_config(Some("sess_hygiene"));
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 6;
    cfg.auto_recall_memory = true;
    let res = engine
        .run_with_media(&ToolContext::new(env.path()), "Help with cargo_widget deployment", vec![user_img.clone()], cfg, |_| {})
        .unwrap();

    assert_eq!(res.final_text, "Skill loaded cleanly.");
    assert!(!env.path().join("should_not_exist.txt").exists(), "mixed skill_load batch must NOT execute write_file");

    let reqs = caller.captured.lock().unwrap();
    match &reqs[0].history[0] {
        HistoryMessage::User { media, .. } => assert_eq!(media, &vec![user_img]),
        other => panic!("expected User message, got {other:?}"),
    }
    let mem_rem = reqs[0].ephemeral_tail_reminders.iter().find(|r| r.tag == "recalled_memory").expect("expected recalled_memory reminder");
    assert!(mem_rem.text.contains("Workspace deployment note"));
    assert!(!mem_rem.text.contains("Code memory"));
    assert!(!mem_rem.text.contains("Other workspace"));

    let tool_errors: Vec<_> = reqs[1].history.iter().filter_map(|m| match m {
        HistoryMessage::Tool { is_error: true, payload, .. } => Some(payload.to_model_value()),
        _ => None,
    }).collect();
    assert_eq!(tool_errors.len(), 2);
    assert!(tool_errors.iter().all(|v| v["error"] == "mixed_skill_load_batch"));

    let persisted_usage = crate::load_session_usage(&env.store, "sess_hygiene");
    assert_eq!(persisted_usage.input_tokens, 450);
    assert_eq!(persisted_usage.output_tokens, 45);
    assert_eq!(persisted_usage.cache_read_tokens, 200);
    assert!(persisted_usage.usage_reported);
}

#[test]
fn subagent_safe_stop_and_durable_snapshot_persistence() {
    let env = TestEnv::new();
    let (entered, release) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    let (e_c, r_c) = (Arc::clone(&entered), Arc::clone(&release));
    let caller = fn_caller(move |_, _, _, _| {
        e_c.store(true, std::sync::atomic::Ordering::SeqCst);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1_000);
        while !r_c.load(std::sync::atomic::Ordering::Relaxed) && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Ok(text_response("slow_1", "Finished slowly"))
    });

    let mgr = Arc::new(crate::SubagentManager::new(env.store.clone(), caller.clone()));
    mgr.configure_parent(mock_route(ModelProtocol::OpenAiChat), allow_all_policy());
    let spawned = mgr.spawn(&ToolContext::new(env.path()), "SlowWorker".into(), String::new(), "Do work".into(), true, 4).unwrap();

    let enter_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !entered.load(std::sync::atomic::Ordering::SeqCst) && std::time::Instant::now() < enter_deadline {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(entered.load(std::sync::atomic::Ordering::SeqCst));

    let stopping = mgr.stop(&spawned.task_id).unwrap();
    assert_eq!(stopping.status, crate::TaskStatus::Running);
    assert!(stopping.cancelling);
    assert!(stopping.ended_at_ms.is_none());

    release.store(true, std::sync::atomic::Ordering::SeqCst);
    let final_snap = mgr.wait(&spawned.task_id, 2_000).unwrap();
    assert_eq!(final_snap.status, crate::TaskStatus::Stopped);
    assert!(!final_snap.cancelling);
    assert!(final_snap.ended_at_ms.is_some());

    let restarted_mgr = crate::SubagentManager::new(env.store.clone(), caller);
    let restored = restarted_mgr.read(&spawned.task_id).unwrap();
    assert_eq!(restored.task_id, spawned.task_id);
    assert_eq!(restored.status, crate::TaskStatus::Stopped);
    assert!(restarted_mgr.list().iter().any(|t| t.task_id == spawned.task_id));
}

#[test]
fn loop_guard_canonical_sort_investigation_stall_and_hard_circuit_breaker() {
    let mut guard = LoopGuard::default();
    let ok = nola_types::ToolExecutionResult::ok_text("ok");
    let ab = vec![
        ("read_file".into(), json!({"path": "a.rs", "start_line": 1}), ok.clone()),
        ("read_file".into(), json!({"path": "b.rs", "start_line": 1}), ok.clone()),
    ];
    let ba = vec![ab[1].clone(), ab[0].clone()];
    assert_eq!(guard.observe_batch_verdict(&ab), crate::LoopGuardVerdict::Continue);
    assert_eq!(guard.observe_batch_verdict(&ba), crate::LoopGuardVerdict::Continue);
    assert!(matches!(guard.observe_batch_verdict(&ab), crate::LoopGuardVerdict::Remind(r) if r.tag == "loop_guard"));
    for _ in 0..2 {
        assert!(matches!(guard.observe_batch_verdict(&ba), crate::LoopGuardVerdict::Remind(_)));
    }
    assert!(matches!(guard.observe_batch_verdict(&ab), crate::LoopGuardVerdict::TerminateNoProgress(msg) if msg.contains("circuit breaker")));

    let mut inv_guard = LoopGuard::default();
    let id_a = crate::investigation_identity("read_file", &json!({"path": "./src/lib.rs", "start_line": 1, "end_line": 50})).unwrap();
    let id_a2 = crate::investigation_identity("read_file", &json!({"path": "src/lib.rs", "start_line": 51, "end_line": 100})).unwrap();
    assert_eq!(id_a, id_a2);

    let mk = |path: &str, start: u64| vec![("read_file".into(), json!({"path": path, "start_line": start}), ok.clone())];
    for (p, s) in [("a.rs", 1), ("b.rs", 1), ("a.rs", 50), ("b.rs", 50)] {
        assert_eq!(inv_guard.observe_batch_verdict(&mk(p, s)), crate::LoopGuardVerdict::Continue);
    }
    for (p, s) in [("a.rs", 100), ("b.rs", 100), ("a.rs", 150)] {
        assert!(matches!(inv_guard.observe_batch_verdict(&mk(p, s)), crate::LoopGuardVerdict::Remind(r) if r.tag == "investigation_stall"));
    }
    assert!(matches!(inv_guard.observe_batch_verdict(&mk("b.rs", 150)), crate::LoopGuardVerdict::TerminateNoProgress(msg) if msg.contains("investigation")));

    let env = TestEnv::new();
    std::fs::write(env.path().join("a.txt"), "hello").unwrap();
    let caller = fn_caller(|_, _, _, _| Ok(tool_response("loop", vec![tool_call("c_loop", "read_file", json!({"path": "a.txt"}))])));
    let mut cfg = default_run_config(Some("sess_cb"));
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 0;
    let res = env.engine(caller).run(&ToolContext::new(env.path()), "Read a.txt forever", cfg, |_| {}).unwrap();
    assert_eq!(res.steps, 6, "circuit breaker must stop after 6 identical batches");
    assert!(!res.cancelled);
    assert_eq!(res.stop_reason.as_deref(), Some("no_progress"));
    assert!(res.final_text.contains("No-progress circuit breaker triggered"), "expected structured no-progress summary, got: {}", res.final_text);
}

#[test]
fn cancellation_fallbacks_code_mode_dispatcher_and_plan_mode_durable_grants() {
    let env = TestEnv::new();
    std::fs::write(env.path().join("note.txt"), "hello_from_file").unwrap();
    let seen_cancel_flag = Arc::new(Mutex::new(false));
    let (sf, st) = (Arc::clone(&seen_cancel_flag), env.store.clone());
    let cancel_caller = cancellable_fn_caller(move |_, _, call_params, _, on_delta| {
        *sf.lock().unwrap() = call_params.cancel.is_some() && call_params.on_stream_reset.is_some();
        on_delta(ModelStreamDelta::Text("discard retry fragment".into()));
        call_params.on_stream_reset.as_ref().unwrap()();
        on_delta(ModelStreamDelta::Reasoning("partial reasoning".into()));
        on_delta(ModelStreamDelta::Text("surviving fragment".into()));
        st.set_kv("cancel_requested:sess_cancel", &json!({"requested_at_ms": nola_types::now_ms()})).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while !call_params.cancel.as_ref().unwrap().load(std::sync::atomic::Ordering::Acquire) {
            assert!(std::time::Instant::now() < deadline, "host cancellation never reached the active call");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        Err(LlmError::Cancelled)
    });
    let ctx = ToolContext::new(env.path());
    let mut cfg = test_run_config(Some("sess_cancel"), mock_route(ModelProtocol::OpenAiChat), EffectivePolicy::default());
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 4;
    let cancel_res = env.engine(cancel_caller).run(&ctx, "Cancel mid-flight", cfg, |_| {}).unwrap();
    assert!(cancel_res.cancelled);
    assert!(*seen_cancel_flag.lock().unwrap());
    assert_eq!(cancel_res.final_text, "surviving fragment");
    let saved = env.store.get_kv("session_state:sess_cancel").unwrap().unwrap();
    let last = saved["history"].as_array().unwrap().last().unwrap();
    assert_eq!(last["content"], "surviving fragment");
    assert_eq!(last["reasoning"], "partial reasoning");

    let primary = mock_route(ModelProtocol::OpenAiChat);
    let http = crate::HttpModelCaller::new(1).unwrap();
    assert!(http.discloses_externally(&primary));
    let http = http.with_local_runtime_verifier(|route| route.connection_id == "mock");
    assert!(!http.discloses_externally(&primary));
    let mut fallback = primary.clone();
    fallback.connection_id = "unverified-relay".into();
    assert!(http.with_fallbacks(vec![fallback]).discloses_externally(&primary));

    let session_id = "sess_plan_and_code";
    nola_store::conversation_access::bind_child(&env.store, session_id, "group-owner").unwrap();
    env.store.set_kv("conversation_access:group-owner", &json!(["web", "memory"])).unwrap();
    let ns = crate::workspace_memory_namespace(env.path());
    env.store
        .upsert_memory(&nola_types::MemoryItem {
            id: "restricted".into(),
            namespace: ns.clone(),
            title: "Inspect plan".into(),
            content: "hidden-recall-marker".into(),
            tags: vec![ns],
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();
    crate::set_plan_mode(&env.store, session_id, true).unwrap();
    assert!(crate::is_plan_mode(&env.store, session_id));

    let planning = Arc::new(crate::PlanningState::default());
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_planning_tools(env.store.clone(), &planning, &mut reg);

    let code_caller = Arc::new(ScriptedCaller::new(vec![
        tool_response("c1", vec![tool_call("js_1", "code_exec", json!({
            "code": r#"
                const r = tools.read_file({ path: "note.txt" });
                let blocked = null;
                try {
                    tools.write_file({ path: "blocked.txt", content: "nope" });
                } catch (e) {
                    blocked = String(e.message || e);
                }
                let webError = "";
                try { tools.web_fetch({url:"https://example.invalid"}); } catch (e) { webError = String(e); }
                const discovered = tools.tool_search({query:"web_fetch"});
                return { hasTools: ALL_TOOLS.includes("read_file"), content: r.content, blocked,
                    webVisible: ALL_TOOLS.includes("web_fetch"), webError,
                    webFound: discovered.tools.some(t => t.name === "web_fetch") };
            "#
        }))]),
        tool_response("c2", vec![tool_call("plan_1", "propose_agent_plan", json!({"title": "Safe Migration Plan", "content": "1. Edit note.txt\n2. Verify"}))]),
        tool_response("stale-read", vec![tool_call("late-read", "read_file", json!({"path": "note.txt"}))]),
        text_response("c3", "Plan proposed."),
    ]));

    let engine2 = AgentEngine::new(env.store.clone(), Arc::new(reg), code_caller.clone())
        .with_source_delivery_check(|store, owner, source, _| Ok(store.get_kv(&format!("revoked:{owner}:{source}"))?.is_none()));
    let mut cfg2 = default_run_config(Some(session_id));
    cfg2.frozen_system_blocks = vec![FrozenSystemBlock::from_conversation_source("doc", "synthetic reference".into())];
    cfg2.host_capabilities = HostCapabilities::default();
    cfg2.max_steps = 6;
    cfg2.force_tool_set = ForceToolSet::All;
    cfg2.auto_recall_memory = true;
    let run_res = engine2
        .run(&ctx, "Inspect and propose plan", cfg2, |ev| {
            if matches!(ev, crate::AgentEvent::ToolStarted { ref call_id, .. } if call_id == "late-read") {
                env.store.set_kv("conversation_access:group-owner", &json!(["files", "web", "memory"])).unwrap();
                env.store.set_kv(&format!("revoked:{session_id}:doc"), &json!(true)).unwrap();
            }
        })
        .unwrap();
    assert_eq!(run_res.final_text, "Plan proposed.");
    assert!(!env.path().join("blocked.txt").exists(), "Plan Mode must block write_file inside code_exec");

    let captured = code_caller.captured.lock().unwrap();
    assert!(captured[0].frozen_system_prefix.iter().any(|b| b.conversation_source_id() == Some("doc")));
    assert!(captured.last().unwrap().frozen_system_prefix.iter().all(|b| b.conversation_source_id().is_none()));
    let js_tool_msg = captured[1]
        .history
        .iter()
        .find_map(|m| match m {
            HistoryMessage::Tool { tool_name, payload, .. } if tool_name == "code_exec" => Some(payload.to_model_value()),
            _ => None,
        })
        .expect("expected code_exec tool result");
    assert!(!captured[0].prefix_stable_tools.iter().any(|s| s.name == "web_fetch"));
    assert!(!captured[0].ephemeral_tail_reminders.iter().any(|r| r.tag == "recalled_memory"));
    assert_eq!(js_tool_msg["result"]["webVisible"], false);
    assert_eq!(js_tool_msg["result"]["webFound"], false);
    let web_err = js_tool_msg["result"]["webError"].as_str().unwrap();
    assert!(web_err.contains("conversation_access_denied") || web_err.contains("not allowed in this code_exec context"), "unexpected webError: {web_err}");
    let last = captured.last().unwrap();
    assert!(!last.prefix_stable_tools.iter().any(|s| s.name == "read_file"));
    assert!(last.history.iter().any(|m| matches!(m, HistoryMessage::Tool { call_id, is_error: true, payload, .. } if call_id == "late-read" && payload.to_model_string().contains("conversation_access_denied"))));
    assert_eq!(js_tool_msg["result"]["hasTools"], true);
    assert!(js_tool_msg["result"]["content"].as_str().unwrap().contains("hello_from_file"));
    assert!(js_tool_msg["result"]["blocked"].as_str().unwrap().contains("plan_mode_blocked"));

    let plan = crate::load_session_plan(&env.store, session_id);
    assert_eq!(plan["revision"], 1);
    assert!(plan["previous_revision"].is_null());
    assert_eq!(plan["status"], "proposed");
    assert_eq!(plan["content"], "1. Edit note.txt\n2. Verify");

    let approved = crate::approve_agent_plan(&env.store, session_id).unwrap();
    assert_eq!(approved["status"], "approved");
    assert!(!crate::is_plan_mode(&env.store, session_id));

    let approval_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let approval_calls_cb = Arc::clone(&approval_calls);
    let mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() },
        HookRunner::default(),
        Some(Arc::new(move |_, _, _| {
            approval_calls_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            true
        })),
    )
    .with_persistence(env.store.clone(), "sess_grant_test");
    let reg_std = ToolRegistry::with_builtin_tools();
    std::fs::write(ctx.workspace_root.join("approved.txt"), "v0").unwrap();
    let _ = reg_std.execute("read_file", &ctx, json!({"path": "approved.txt"}));
    assert!(!mw.execute(&reg_std, &ctx, "write_file", json!({"path": "approved.txt", "content": "v1"})).result.is_error);
    assert_eq!(approval_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

    let args = json!({"path": "approved.txt", "content": "v2"});
    assert!(!mw.execute(&reg_std, &ctx, "write_file", args.clone()).result.is_error);
    assert_eq!(approval_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    let old = crate::DurablePermissionGrant::for_approval(Some("sess_grant_test".into()), &ctx.workspace_root, "write_file", crate::policy::primary_resource_pattern("write_file", &args, &ctx.workspace_root));
    env.store.put_module_record("permission_grant", &old.id, &old).unwrap();
    assert!(crate::load_active_permission_grants(&env.store, "sess_grant_test", &ctx.workspace_root).is_empty());
    crate::policy::persist_session_target_approval(&env.store, "sess_grant_test", &ctx.workspace_root, "write_file", &args).unwrap();

    let mut reloaded_policy = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };
    reloaded_policy.apply_durable_grants(&env.store, "sess_grant_test", &ctx.workspace_root);
    let mw2 = crate::ToolExecutionMiddleware::new(reloaded_policy, HookRunner::default(), None);
    assert!(!mw2.execute(&reg_std, &ctx, "write_file", json!({"path": "approved.txt", "content": "v2"})).result.is_error, "durable permission grant must auto-allow on reload");
}

#[test]
fn compaction_reasoning_none_lineage_and_loop_breaker() {
    let env = TestEnv::new();
    let history: Vec<HistoryMessage> = (0..10)
        .flat_map(|i| [
            user_msg(format!("Step {i}: {}", "data ".repeat(400))),
            HistoryMessage::Assistant {
                content: format!("Ack {i}: {}", "resp ".repeat(400)),
                reasoning: Some("thought ".repeat(200)),
                tool_calls: vec![],
                continuation: None,
            },
        ])
        .collect();
    let mut hist_clone = history.clone();
    let report = compact_history(&mut hist_clone, ContextBudget::for_window(8_192, false), 0, None);
    let lineage = report.lineage.expect("expected CompactionSummaryMetadata lineage");
    assert_eq!(lineage.start_index, 0);
    assert!(lineage.message_count >= 2);
    assert_eq!(lineage.end_index, lineage.message_count);
    assert_eq!(lineage.source_sha256.len(), 64);

    let mut reasoning_route = mock_route(ModelProtocol::OpenAiChat);
    reasoning_route.context_window = 8_192;
    reasoning_route.capabilities.reasoning = true;
    reasoning_route.reasoning_effort = Some("high".into());
    env.store
        .set_kv("session_state:sess_comp_route", &json!({"history": history, "policy": EffectivePolicy::default(), "activated_tools": []}))
        .unwrap();
    let captured_route = Arc::new(Mutex::new(None::<ModelRouteConfig>));
    let captured_req = Arc::new(Mutex::new(None::<StructuredModelRequest>));
    let captured_params = Arc::new(Mutex::new(None::<nola_llm::CallParams>));
    let (cr, cq, cp) = (Arc::clone(&captured_route), Arc::clone(&captured_req), Arc::clone(&captured_params));
    let caller = cancellable_fn_caller(move |route, req, call_params, _, _| {
        if req.frozen_system_prefix.iter().any(|b| b.id == "compaction_summarizer") {
            *cr.lock().unwrap() = Some(route.clone());
            *cq.lock().unwrap() = Some(req.clone());
            *cp.lock().unwrap() = Some(call_params.clone());
            return Ok(text_response("sum", "Concise summary"));
        }
        Ok(text_response("main", "Done."))
    });
    let mut cfg = test_run_config(Some("sess_comp_route"), reasoning_route, EffectivePolicy::default());
    cfg.resume = true;
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 2;
    let _ = env.engine(caller).run(&ToolContext::new(env.path()), "Continue", cfg, |_| {}).unwrap();
    let sum_route = captured_route.lock().unwrap().clone().expect("summarizer called");
    let sum_req = captured_req.lock().unwrap().clone().unwrap();
    let sum_params = captured_params.lock().unwrap().clone().unwrap();
    assert!(sum_req.frozen_system_prefix[0].text.contains("halve the entire prior request"));
    assert!(sum_req.max_output_tokens <= 2048);
    assert_eq!(sum_route.reasoning_effort.as_deref(), Some("none"));
    assert!(!sum_route.capabilities.reasoning);
    assert_eq!(sum_req.max_output_tokens, 2_048);
    assert_eq!(sum_params.generation.thinking_budget, Some(0));

    let mut breaker = crate::CompactionLoopBreaker::default();
    assert!(!breaker.record_attempt(1_000, 950));
    assert!(!breaker.record_attempt(1_000, 900));
    assert!(!breaker.record_attempt(1_000, 800));
    assert_eq!(breaker.consecutive_compactions, 0);
    assert!(!breaker.record_attempt(1_000, 950));
    assert!(!breaker.record_attempt(1_000, 900));
    assert!(breaker.record_attempt(1_000, 860));
    assert!(breaker.is_blocked());
}

#[test]
fn subagents_parallel_wait_worktree_watchdog_reconcile_inbox_and_tool_factory() {
    let env = TestEnv::new();
    init_test_git_repo(env.path(), "README.md", "init\n");

    struct CustomEchoTool;
    impl nola_tools::ToolHandler for CustomEchoTool {
        fn spec(&self) -> nola_types::ToolSpec {
            let mut s = make_tool_spec("custom_echo", nola_types::CapabilityDomain::System, true);
            s.schema.parameters = json!({"type": "object", "properties": {"msg": {"type": "string"}}});
            s
        }
        fn execute(&self, _ctx: &ToolContext, args: serde_json::Value) -> nola_types::ToolExecutionResult {
            nola_types::ToolExecutionResult::ok_text(format!("ECHO:{}", args.get("msg").and_then(|v| v.as_str()).unwrap_or("")))
        }
    }

    let parent_inbox = Arc::new(Mutex::new(Vec::<String>::new()));
    env.store
        .put_module_record(
            "durable_task",
            "task_orphan1",
            &crate::SubagentTaskSnapshot {
                task_id: "task_orphan1".into(),
                role: "CrashedWorker".into(),
                session_id: "sub_orphan1".into(),
                status: crate::TaskStatus::Running,
                cancelling: false,
                output: String::new(),
                error: None,
                steps: 1,
                started_at_ms: 1_000,
                ended_at_ms: None,
                worktree_path: None,
                branch: None,
                parent_session_id: None,
                parent_task_id: None,
                prompt_summary: None,
                model: None,
                active_tool: None,
                last_event_summary: None,
            },
        )
        .unwrap();

    let caller = Arc::new(ScriptedCaller::new(vec![
        tool_response("w1", vec![tool_call("e1", "custom_echo", json!({"msg": "inherited"}))]),
        text_response("w2", "Task 1 done."),
        text_response("w3", "Task 2 done."),
    ]));
    let mgr = Arc::new(
        crate::SubagentManager::new(env.store.clone(), caller)
            .with_parent_inbox(Arc::clone(&parent_inbox))
            .with_tool_factory(Arc::new(|_| {
                let mut r = ToolRegistry::with_builtin_tools();
                r.register(Arc::new(CustomEchoTool));
                r
            })),
    );
    assert_eq!(mgr.reconcile_orphaned_tasks(), 1);
    assert_eq!(mgr.read("task_orphan1").unwrap().status, crate::TaskStatus::Interrupted);
    mgr.configure_parent(mock_route(ModelProtocol::OpenAiChat), allow_all_policy());

    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&mgr, &mut reg);
    let ctx = ToolContext::new(env.path());
    mgr.set_parent_inbox_for(&ctx.session_id, Arc::clone(&parent_inbox));

    let s1 = reg.execute("spawn_agent", &ctx, json!({"role": "Worker1", "prompt": "Echo", "background": true, "worktree": true}));
    assert!(!s1.is_error, "spawn_agent worktree failed: {:?}", s1.payload);
    let s1_val = s1.payload.to_model_value();
    let tid1 = s1_val["task_id"].as_str().unwrap().to_string();
    let wt_path = s1_val["worktree_path"].as_str().expect("expected worktree_path");
    assert!(s1_val["branch"].as_str().expect("expected branch").starts_with("nola-task-"));
    assert!(std::path::Path::new(wt_path).exists());

    let s2 = reg.execute("spawn_agent", &ctx, json!({"role": "Worker2", "prompt": "Quick", "background": true}));
    assert!(!s2.is_error);
    let tid2 = s2.payload.to_model_value()["task_id"].as_str().unwrap().to_string();

    let waited = reg.execute("task_control", &ctx, json!({"action": "wait", "task_ids": [tid1, tid2], "wait_mode": "all", "wait_ms": 5000}));
    assert!(!waited.is_error, "parallel wait failed: {:?}", waited.payload);
    let wv = waited.payload.to_model_value();
    assert_eq!(wv["completed_count"], 2);
    assert_eq!(wv["total"], 2);

    let inbox_msgs = parent_inbox.lock().unwrap();
    assert_eq!(inbox_msgs.len(), 2);
    assert!(inbox_msgs.iter().any(|m| m.contains(&tid1)));
    assert!(inbox_msgs.iter().any(|m| m.contains(&tid2)));

    let _ = mgr.stop(&tid1).unwrap();
    assert!(!std::path::Path::new(wt_path).exists());
}

#[test]
fn full_json_schema_validation_and_verification_closure_tracking() {
    let schema = json!({
        "type": "object",
        "required": ["status", "items"],
        "additionalProperties": false,
        "properties": {
            "status": { "type": "string", "enum": ["ok", "warn"] },
            "count": { "type": "integer" },
            "items": {
                "type": "array",
                "items": {
                    "type": "object",
                    "required": ["name"],
                    "properties": { "name": { "type": "string" } },
                    "additionalProperties": false
                }
            }
        }
    });
    assert!(crate::validate_json_output(r#"{"status":"ok","count":3,"items":[{"name":"a"},{"name":"b"}]}"#, &schema).is_ok());
    for bad in [
        r#"{"status":"bad","items":[]}"#,
        r#"{"status":"ok","items":[],"extra":1}"#,
        r#"{"status":"ok","items":[{"name":123}]}"#,
        r#"{"status":"ok","count":1.5,"items":[]}"#,
    ] {
        assert!(crate::validate_json_output(bad, &schema).is_err());
    }

    let env = TestEnv::new();
    let caller = Arc::new(ScriptedCaller::new(vec![
        tool_response("v1", vec![tool_call("w1", "write_file", json!({"path": "out.txt", "content": "hello"}))]),
        tool_response("v2", vec![tool_call("b1", "bash", json!({"command": "test -f out.txt"}))]),
        text_response("v3", "Verified."),
    ]));
    let mut cfg = default_run_config(Some("sess_verify"));
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 5;
    let res = env.engine(caller).run(&env.ctx, "Write and verify out.txt", cfg, |_| {}).unwrap();
    let summary = res.verification.expect("expected verification summary");
    assert_eq!(summary.modified_files.len(), 1);
    assert!(summary.modified_files[0].verified_after_edit);
    assert!(summary.all_modified_verified);
    assert_eq!(summary.verification_checks.len(), 1);
    assert!(summary.verification_checks[0].passed);
    assert!(env.store.get_kv("turn_verification:sess_verify").unwrap().is_some());
}

#[test]
fn subagent_watchdog_timeout_wait_any_and_modified_worktree_preserved() {
    let env = TestEnv::new();
    init_test_git_repo(env.path(), "base.txt", "base\n");

    let caller = cancellable_fn_caller(|_, _, call_params, _, _| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if call_params.cancel.as_ref().is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed)) {
                return Err(LlmError::Cancelled);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Ok(text_response("late", "Too late"))
    });
    let mgr = Arc::new(crate::SubagentManager::new(env.store.clone(), caller));
    mgr.configure_parent(mock_route(ModelProtocol::OpenAiChat), allow_all_policy());
    let ctx = ToolContext::new(env.path());
    let snap = mgr
        .spawn_with_full_options(
            &ctx,
            "WatchdogTest".into(),
            String::new(),
            "Run slow".into(),
            true,
            4,
            crate::SubagentSpawnOptions { worktree: true, timeout_secs: Some(1), ..Default::default() },
        )
        .unwrap();
    assert_eq!(nola_store::conversation_access::lineage(&env.store, &snap.session_id).unwrap(), vec![snap.session_id.clone(), ctx.session_id.clone()]);
    let wt_path = snap.worktree_path.clone().expect("expected worktree");
    std::fs::write(std::path::Path::new(&wt_path).join("work.txt"), "changes\n").unwrap();

    let done = mgr.wait_many(&[snap.task_id.clone()], crate::WaitMode::Any, 4_000).unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].status, crate::TaskStatus::Failed);
    assert!(done[0].error.as_deref().unwrap_or("").contains("watchdog timeout"));

    let _ = mgr.stop(&snap.task_id).unwrap();
    assert!(std::path::Path::new(&wt_path).exists(), "modified worktree must be preserved on stop");
}

#[test]
fn list_experts_tool_and_nola_internal_state_bash_guard_work() {
    let env = TestEnv::new();
    env.store
        .put_module_record(
            "expert_peer",
            "exp-leijun",
            &json!({"id": "exp-leijun", "name": "雷军", "role": "specialist", "description": "小米创始人", "system_prompt": "", "availability": "active", "allowed_tools": [], "updated_at_ms": 1795794933650i64}),
        )
        .unwrap();

    let mgr = Arc::new(crate::SubagentManager::new(env.store.clone(), Arc::new(ScriptedCaller::new(vec![]))));
    let mut registry = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&mgr, &mut registry);
    let ctx = ToolContext::new(env.path());
    let res = registry.get("list_experts").expect("list_experts registered").execute(&ctx, json!({}));
    assert!(!res.is_error);
    let payload_str = serde_json::to_string(&res.payload).unwrap();
    assert!(payload_str.contains("雷军"), "expected 雷军 in list_experts payload: {payload_str}");

    assert!(crate::policy::bash_command_sensitive_reason("ls ~/.nola").is_some());
    assert!(crate::policy::bash_command_sensitive_reason(r#"cd "/Users/me/Library/Application Support/Nola"; sqlite3 State/nola-v4.db ".tables""#).is_some());
    assert!(crate::policy::bash_command_sensitive_reason("cargo test --lib").is_none());

    let mw = crate::ToolExecutionMiddleware::new(EffectivePolicy::default(), HookRunner::default(), Some(Arc::new(|_, _, _| true)))
        .with_persistence(env.store.clone(), "sess-sensitive");
    let _ = mw.execute(&registry, &ctx, "bash", json!({"command": "echo sqlite3 State/nola-v4.db"}));
    assert!(env.store.list_module_records::<serde_json::Value>("permission_grant").unwrap_or_default().is_empty(), "sensitive bash commands must never persist durable permission_grant records");
}

#[test]
fn resume_honors_permission_profile_upgrade_and_downgrade() {
    let env = TestEnv::new();
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let ctx = ToolContext::new(env.path());
    let sid = "sess-perm-switch";

    let make_cfg = |resume: bool, profile: PermissionProfile| {
        let mut pol = policy_with(profile);
        pol.workspace_trusted = profile == PermissionProfile::AllowAll;
        let mut cfg = test_run_config(Some(sid), mock_route(ModelProtocol::OpenAiChat), pol);
        cfg.resume = resume;
        cfg.frozen_system_blocks = vec![];
        cfg.max_steps = 6;
        cfg
    };

    AgentEngine::new(env.store.clone(), Arc::clone(&registry), Arc::new(ScriptedCaller::new(vec![text_response("r1", "turn1 ok")])))
        .run(&ctx, "hello", make_cfg(false, PermissionProfile::Cautious), |_| {})
        .unwrap();

    let caller2 = Arc::new(ScriptedCaller::new(vec![
        tool_response("r2a", vec![tool_call("tc-bash-allow", "bash", json!({"command": "echo PERM_UPGRADE_OK"}))]),
        text_response("r2b", "done"),
    ]));
    let mut bash_errored_on_allow = None;
    AgentEngine::new(env.store.clone(), Arc::clone(&registry), caller2)
        .run(&ctx, "run bash", make_cfg(true, PermissionProfile::AllowAll), |ev| {
            if let crate::AgentEvent::ToolFinished { name, is_error, .. } = ev {
                if name == "bash" { bash_errored_on_allow = Some(is_error); }
            }
        })
        .unwrap();
    assert_eq!(bash_errored_on_allow, Some(false), "upgrading session from Cautious to AllowAll on resume must execute bash without blocking");

    let state_key = format!("session_state:{sid}");
    let mut old_state = env.store.get_kv(&state_key).unwrap().unwrap();
    let target = crate::policy::primary_resource_pattern("bash", &json!({"command":"echo SHOULD_ASK"}), env.path());
    let old_grant = crate::DurablePermissionGrant::for_approval(Some(sid.into()), env.path(), "bash", target);
    old_state["policy"]["rules"] = json!([old_grant.rule]);
    env.store.set_kv(&state_key, &old_state).unwrap();

    let caller3 = Arc::new(ScriptedCaller::new(vec![
        tool_response("r3a", vec![tool_call("tc-bash-deny", "bash", json!({"command": "echo SHOULD_ASK > should_ask.txt"}))]),
        text_response("r3b", "blocked"),
    ]));
    let mut bash_errored_on_cautious = None;
    AgentEngine::new(env.store.clone(), Arc::clone(&registry), caller3)
        .run(&ctx, "run bash cautious", make_cfg(true, PermissionProfile::Cautious), |ev| {
            if let crate::AgentEvent::ToolFinished { name, is_error, .. } = ev {
                if name == "bash" { bash_errored_on_cautious = Some(is_error); }
            }
        })
        .unwrap();
    assert_eq!(bash_errored_on_cautious, Some(true), "downgrading session from AllowAll back to Cautious on resume must block unapproved bash");
}

#[test]
fn real_scenario_oversized_read_file_spill_and_tool_output_recovery_on_uuid_session() {
    let env = TestEnv::new();
    let mut big_content = String::new();
    for i in 1..=900 {
        let marker = match i {
            1 => "MARKER_START_001",
            450 => "MARKER_MIDDLE_450",
            777 => "NEEDLE_SECRET_777",
            900 => "MARKER_END_900",
            _ => "telemetry_pad_payload",
        };
        big_content.push_str(&format!("line_{i:04}: {marker}\n"));
    }
    assert!(big_content.len() > 26 * 1024);
    std::fs::write(env.path().join("big_report.log"), &big_content).unwrap();

    let captured = Arc::new(Mutex::new(Vec::<StructuredModelRequest>::new()));
    let step = Arc::new(Mutex::new(0usize));
    let (cap_c, step_c) = (Arc::clone(&captured), Arc::clone(&step));
    let caller = fn_caller(move |_, req, _, _| {
        cap_c.lock().unwrap().push(req.clone());
        let mut s = step_c.lock().unwrap();
        *s += 1;
        match *s {
            1 => Ok(tool_response("sp1", vec![tool_call("call_read_big", "read_file", json!({"path": "big_report.log", "start_line": 1, "end_line": 900}))])),
            2 => {
                let output_id = req
                    .history
                    .iter()
                    .rev()
                    .find_map(|m| match m {
                        HistoryMessage::Tool { tool_name, payload, .. } if tool_name == "read_file" => {
                            let v = payload.to_model_value();
                            assert_eq!(v["spilled"], json!(true));
                            v["output_id"].as_str().map(ToString::to_string)
                        }
                        _ => None,
                    })
                    .expect("expected spilled read_file output_id in history");
                assert!(req.prefix_stable_tools.iter().any(|t| t.name == "tool_output"), "tool_output must be auto-activated after spill");
                Ok(tool_response("sp2", vec![
                    tool_call("call_to_read", "tool_output", json!({"action": "read", "output_id": output_id, "start_line": 448, "end_line": 456})),
                    tool_call("call_to_search", "tool_output", json!({"action": "search", "output_id": output_id, "pattern": "NEEDLE_SECRET_777"})),
                ]))
            }
            _ => Ok(text_response("sp3", "Recovered MARKER_MIDDLE_450 and NEEDLE_SECRET_777.")),
        }
    });

    let mut ctx = ToolContext::new(env.path());
    ctx.output_store = Arc::new(nola_tools::OutputStore::new(env.path().join("spill_dir")));
    let mut cfg = default_run_config(Some("80C7E14C-7A1B-4F32-9D2E-5566778899AA"));
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 6;
    let mut tool_outcomes: Vec<(String, String, bool)> = Vec::new();
    let res = env
        .engine(caller)
        .run(&ctx, "Read big_report.log and inspect middle & secret needle", cfg, |ev| {
            if let crate::AgentEvent::ToolFinished { call_id, name, is_error, .. } = ev {
                tool_outcomes.push((call_id, name, is_error));
            }
        })
        .unwrap();

    assert_eq!(res.final_text, "Recovered MARKER_MIDDLE_450 and NEEDLE_SECRET_777.");
    assert_eq!(
        tool_outcomes,
        vec![
            ("call_read_big".to_string(), "read_file".to_string(), false),
            ("call_to_read".to_string(), "tool_output".to_string(), false),
            ("call_to_search".to_string(), "tool_output".to_string(), false),
        ],
        "both tool_output calls must succeed with is_error == false under UUID session_id"
    );

    let reqs = captured.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    let tool_val = |cid: &str| {
        reqs[2].history.iter().find_map(|m| match m {
            HistoryMessage::Tool { call_id, payload, .. } if call_id == cid => Some(payload.to_model_value()),
            _ => None,
        }).unwrap()
    };
    assert!(tool_val("call_to_read")["content"].as_str().unwrap().contains("MARKER_MIDDLE_450"));
    let search_res = tool_val("call_to_search");
    assert_eq!(search_res["count"], 1);
    assert!(search_res["matches"][0]["text"].as_str().unwrap().contains("NEEDLE_SECRET_777"));
}

#[test]
fn real_scenario_five_turn_permission_matrix_on_same_session() {
    let env = TestEnv::new();
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let mut ctx = ToolContext::new(env.path());
    ctx.sandbox_mode = SandboxMode::Disabled;
    let sid = "sess-5turn-perm-matrix";

    let run_turn = |resume: bool,
                    profile: PermissionProfile,
                    plan_mode: bool,
                    approval: Option<crate::ApprovalCallback>,
                    prompt: &str,
                    calls: Vec<ModelToolCall>,
                    reply: &str| {
        let mut pol = policy_with(profile);
        pol.workspace_trusted = profile == PermissionProfile::AllowAll;
        pol.plan_mode = plan_mode;
        let mut cfg = test_run_config(Some(sid), mock_route(ModelProtocol::OpenAiChat), pol);
        cfg.resume = resume;
        cfg.frozen_system_blocks = vec![];
        cfg.host_capabilities = HostCapabilities::default();
        cfg.approval = approval;
        cfg.max_steps = 6;
        let caller = Arc::new(ScriptedCaller::new(vec![tool_response("ta", calls), text_response("tb", reply)]));
        let mut events = Vec::new();
        AgentEngine::new(env.store.clone(), Arc::clone(&registry), caller)
            .run(&ctx, prompt, cfg, |ev| {
                if let crate::AgentEvent::ToolFinished { call_id, is_error, .. } = ev {
                    events.push((call_id, is_error));
                }
            })
            .unwrap();
        events
    };

    // Turn 1: Cautious + approval=Deny -> bash denied
    let deny_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let deny_count_cb = Arc::clone(&deny_count);
    let t1_events = run_turn(
        false,
        PermissionProfile::Cautious,
        false,
        Some(Arc::new(move |_, _, _| {
            deny_count_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            false
        })),
        "Run bash turn 1",
        vec![tool_call("t1_bash", "bash", json!({"command": "echo turn1_should_deny > turn1.txt"}))],
        "Turn 1 denied.",
    );
    assert_eq!(deny_count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(t1_events, vec![("t1_bash".into(), true)]);

    // Turn 2: Cautious + one-time approvals
    let asked_cmds: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let asked_cmds_cb = Arc::clone(&asked_cmds);
    let t2_events = run_turn(
        true,
        PermissionProfile::Cautious,
        false,
        Some(Arc::new(move |spec, args, _| {
            if spec.schema.name == "bash" {
                if let Some(cmd) = args.get("command").and_then(|v| v.as_str()) {
                    asked_cmds_cb.lock().unwrap().push(cmd.to_string());
                }
            }
            true
        })),
        "Run safe and sensitive bash",
        vec![
            tool_call("t2_safe", "bash", json!({"command": "echo safe_ok > safe.txt"})),
            tool_call("t2_sens_1", "bash", json!({"command": "echo ls ~/.nola"})),
            tool_call("t2_sens_2", "bash", json!({"command": "echo sqlite3 State/nola-v4.db"})),
        ],
        "Turn 2 complete.",
    );
    assert_eq!(t2_events, vec![("t2_safe".into(), false), ("t2_sens_1".into(), false), ("t2_sens_2".into(), false)]);
    assert!(env.path().join("safe.txt").is_file());
    let asked = asked_cmds.lock().unwrap();
    assert_eq!(asked.len(), 3, "all 3 bash calls must ask in Turn 2: {asked:?}");
    assert!(env.store.list_module_records::<serde_json::Value>("permission_grant").unwrap_or_default().is_empty(), "One-time approvals must not create durable grants");

    // Turn 3: AllowAll + approval=None
    let t3_events = run_turn(
        true,
        PermissionProfile::AllowAll,
        false,
        None,
        "Write and edit under AllowAll",
        vec![
            tool_call("t3_bash", "bash", json!({"command": "echo allow_all_ok"})),
            tool_call("t3_write", "write_file", json!({"path": "t3.txt", "content": "hello_v1\n"})),
            tool_call("t3_edit", "edit_file", json!({"path": "t3.txt", "old_text": "hello_v1", "new_text": "hello_v2"})),
        ],
        "Turn 3 done.",
    );
    assert_eq!(t3_events, vec![("t3_bash".into(), false), ("t3_write".into(), false), ("t3_edit".into(), false)]);
    assert_eq!(std::fs::read_to_string(env.path().join("t3.txt")).unwrap(), "hello_v2\n");

    // Turn 4: PlanMode=true (even under AllowAll!)
    let t4_events = run_turn(
        true,
        PermissionProfile::AllowAll,
        true,
        None,
        "Inspect in plan mode",
        vec![
            tool_call("t4_read", "read_file", json!({"path": "t3.txt"})),
            tool_call("t4_glob", "glob", json!({"pattern": "*.txt"})),
            tool_call("t4_grep", "grep", json!({"pattern": "hello_v2"})),
            tool_call("t4_write_blocked", "write_file", json!({"path": "blocked_in_plan.txt", "content": "nope"})),
            tool_call("t4_bash_blocked", "bash", json!({"command": "echo should_be_blocked > blocked_bash.txt"})),
        ],
        "Turn 4 plan mode enforced.",
    );
    assert_eq!(t4_events, vec![
        ("t4_read".into(), false), ("t4_glob".into(), false), ("t4_grep".into(), false),
        ("t4_write_blocked".into(), true), ("t4_bash_blocked".into(), true),
    ]);
    assert!(!env.path().join("blocked_in_plan.txt").exists());

    // Turn 5: Back to Cautious, PlanMode=false, approval=None
    let t5_events = run_turn(
        true,
        PermissionProfile::Cautious,
        false,
        None,
        "Run bash again in Cautious",
        vec![tool_call("t5_bash_blocked", "bash", json!({"command": "python3 -c 'print(123)'"}))],
        "Turn 5 blocked.",
    );
    assert_eq!(t5_events, vec![("t5_bash_blocked".into(), true)]);
}

#[test]
fn real_scenario_checkpoint_undo_redo_across_multi_file_create_edit_delete() {
    let env = TestEnv::new();
    std::fs::write(env.path().join("keep.rs"), "pub fn ver() -> u32 { 1 }\n").unwrap();
    std::fs::write(env.path().join("obsolete.rs"), "pub fn old() {}\n").unwrap();

    let (step, checkpoint_id) = (Arc::new(Mutex::new(0usize)), Arc::new(Mutex::new(String::new())));
    let disk_after_edit = Arc::new(Mutex::new(None::<(String, bool, bool)>));
    let disk_after_restore = Arc::new(Mutex::new(None::<(String, bool)>));
    let disk_after_undo = Arc::new(Mutex::new(None::<(String, bool)>));
    let (s_c, cid_c, dae, dar, dau, ws) = (
        Arc::clone(&step), Arc::clone(&checkpoint_id),
        Arc::clone(&disk_after_edit), Arc::clone(&disk_after_restore), Arc::clone(&disk_after_undo),
        env.path().to_path_buf(),
    );
    let caller = fn_caller(move |_, req, _, _| {
        let mut s = s_c.lock().unwrap();
        *s += 1;
        match *s {
            1 => Ok(tool_response("cp1", vec![
                tool_call("c_ckpt", "workspace_checkpoint", json!({"action": "create", "label": "pre-refactor"})),
                tool_call("c_read", "read_file", json!({"path": "keep.rs"})),
            ])),
            2 => {
                let cid = req.history.iter().find_map(|m| match m {
                    HistoryMessage::Tool { call_id, payload, .. } if call_id == "c_ckpt" => {
                        payload.to_model_value()["checkpoint_id"].as_str().map(ToString::to_string)
                    }
                    _ => None,
                }).expect("expected checkpoint_id");
                *cid_c.lock().unwrap() = cid;
                Ok(tool_response("cp2", vec![
                    tool_call("c_edit", "edit_file", json!({"path": "keep.rs", "old_text": "1", "new_text": "2"})),
                    tool_call("c_create", "write_file", json!({"path": "added.rs", "content": "pub fn new_mod() {}\n"})),
                    tool_call("c_del", "delete_file", json!({"path": "obsolete.rs"})),
                ]))
            }
            3 => {
                *dae.lock().unwrap() = Some((std::fs::read_to_string(ws.join("keep.rs")).unwrap(), ws.join("added.rs").is_file(), ws.join("obsolete.rs").exists()));
                let cid = cid_c.lock().unwrap().clone();
                Ok(tool_response("cp3", vec![tool_call("c_restore", "workspace_checkpoint", json!({"action": "restore", "checkpoint_id": cid}))]))
            }
            4 => {
                *dar.lock().unwrap() = Some((std::fs::read_to_string(ws.join("keep.rs")).unwrap(), ws.join("obsolete.rs").is_file()));
                Ok(tool_response("cp4", vec![tool_call("c_undo", "workspace_checkpoint", json!({"action": "undo"}))]))
            }
            5 => {
                *dau.lock().unwrap() = Some((std::fs::read_to_string(ws.join("keep.rs")).unwrap(), ws.join("obsolete.rs").exists()));
                Ok(tool_response("cp5", vec![tool_call("c_redo", "workspace_checkpoint", json!({"action": "redo"}))]))
            }
            _ => Ok(text_response("cp6", "Checkpoint restore/undo/redo verified.")),
        }
    });

    let mut cfg = default_run_config(Some("sess-ckpt-flow"));
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.force_tool_set = ForceToolSet::All;
    let res = env.engine(caller).run(&ToolContext::new(env.path()), "Checkpoint, refactor, restore, undo, redo", cfg, |_| {}).unwrap();
    assert_eq!(res.final_text, "Checkpoint restore/undo/redo verified.");
    assert_eq!(disk_after_edit.lock().unwrap().as_ref().unwrap(), &("pub fn ver() -> u32 { 2 }\n".to_string(), true, false));
    assert_eq!(disk_after_restore.lock().unwrap().as_ref().unwrap(), &("pub fn ver() -> u32 { 1 }\n".to_string(), true));
    assert_eq!(disk_after_undo.lock().unwrap().as_ref().unwrap(), &("pub fn ver() -> u32 { 2 }\n".to_string(), false));
    assert_eq!(std::fs::read_to_string(env.path().join("keep.rs")).unwrap(), "pub fn ver() -> u32 { 1 }\n");
    assert_eq!(std::fs::read_to_string(env.path().join("obsolete.rs")).unwrap(), "pub fn old() {}\n");
}

#[test]
fn real_scenario_30_turn_compaction_preserves_facts_and_tool_call_pairing() {
    let mut history: Vec<HistoryMessage> = vec![
        user_msg("Remember: Project codename is APOLLO-9 and deployment port is 8443."),
        HistoryMessage::Assistant {
            content: "Recorded project APOLLO-9 on port 8443.".into(),
            reasoning: Some("Storing key constraints APOLLO-9 / 8443.".into()),
            tool_calls: vec![],
            continuation: None,
        },
    ];

    for turn in 2..=30 {
        let call_id = format!("tc_turn_{turn}");
        history.push(user_msg(format!("Turn {turn}: inspect service module_{turn}.rs for APOLLO-9 latency.")));
        history.push(HistoryMessage::Assistant {
            content: String::new(),
            reasoning: Some(format!("Checking module_{turn}.rs {}", "analysis ".repeat(80))),
            tool_calls: vec![tool_call(&call_id, "read_file", json!({"path": format!("src/module_{turn}.rs")}))],
            continuation: None,
        });
        history.push(tool_msg(
            &call_id,
            "read_file",
            ToolModelPayload::structured(
                json!({"path": format!("src/module_{turn}.rs"), "content": format!("// module_{turn}\n{}", "fn work() {}\n".repeat(120))}),
                format!("Read src/module_{turn}.rs"),
            ),
        ));
        history.push(assistant_msg(format!("Turn {turn} complete: module_{turn}.rs looks healthy."), vec![]));
    }

    let active_request = "Settle batch 13 into close-013.json. Keep the prior receipts intact.";
    history.push(user_msg(active_request));
    for index in 0..12 {
        let id = format!("ledger_{index}");
        history.push(assistant_msg("", vec![tool_call(&id, "read_file", json!({"path": id}))]));
        history.push(tool_text_msg(&id, "read_file", "posted +2"));
    }

    let before_len = history.len();
    assert!(before_len > 100);

    let summarizer = |msgs: &[HistoryMessage]| -> Option<String> {
        let joined = serde_json::to_string(msgs).unwrap_or_default();
        let mut summary = String::from("Compacted conversation summary:\n");
        if joined.contains("APOLLO-9") { summary.push_str("- Project codename: APOLLO-9\n"); }
        if joined.contains("8443") { summary.push_str("- Deployment port: 8443\n"); }
        summary.push_str("- Inspected modules 2..28 cleanly.\n");
        Some(summary)
    };

    let budget = ContextBudget::for_window(16_384, false);
    let report = compact_history(&mut history, budget, 1_000, Some(&summarizer));
    assert_eq!(history.iter().filter(|msg| matches!(msg, HistoryMessage::User { content, .. } if content == active_request)).count(), 1);
    assert!(report.saved_tokens() > 0, "compaction must save tokens");
    assert!(history.len() < before_len, "compacted message count ({}) must be < original ({before_len})", history.len());
    let hard_limit = budget.history_budget(1_000, budget.prompt_token_limit());
    assert!(report.tokens_after <= hard_limit, "tokens_after ({}) must be <= hard_limit ({hard_limit})", report.tokens_after);

    let full_serialized = serde_json::to_string(&history).unwrap();
    assert!(full_serialized.contains("APOLLO-9"), "compacted history must preserve key user fact APOLLO-9");
    assert!(full_serialized.contains("8443"), "compacted history must preserve key user fact 8443");

    let mut i = 0;
    while i < history.len() {
        match &history[i] {
            HistoryMessage::Tool { call_id, .. } => panic!("orphaned Tool message '{call_id}' at index {i} without preceding Assistant tool_call"),
            HistoryMessage::Assistant { tool_calls, .. } if !tool_calls.is_empty() => {
                let expected: Vec<&str> = tool_calls.iter().map(|tc| tc.call_id.as_str()).collect();
                let mut seen: Vec<&str> = Vec::new();
                let mut j = i + 1;
                while j < history.len() {
                    if let HistoryMessage::Tool { call_id, .. } = &history[j] {
                        seen.push(call_id.as_str());
                        j += 1;
                    } else {
                        break;
                    }
                }
                assert_eq!(seen, expected, "tool_call/tool_result mismatch at assistant index {i}");
                i = j;
            }
            _ => i += 1,
        }
    }

    let req = StructuredModelRequest {
        frozen_system_prefix: vec![FrozenSystemBlock { id: "sys".into(), text: "System".into() }],
        prefix_stable_tools: vec![],
        history,
        ephemeral_tail_reminders: vec![],
        max_output_tokens: 4096,
        json_schema: None,
    };
    for proto in [ModelProtocol::OpenAiChat, ModelProtocol::AnthropicMessages] {
        let built = adapter_for(proto).build_request(&mock_route(proto), &req, false).expect("compacted history must serialize cleanly");
        assert!(built.body["messages"].as_array().is_some_and(|a| !a.is_empty()));
    }
}

#[test]
fn real_scenario_multistep_streaming_event_order_strict_chronology() {
    let env = TestEnv::new();
    std::fs::write(env.path().join("readme.md"), "# Nola Engine\nStatus: GREEN\n").unwrap();

    let step = Mutex::new(0usize);
    let caller = fn_caller(move |_, _, _, on_delta| {
        let mut s = step.lock().unwrap();
        *s += 1;
        if *s == 1 {
            on_delta(ModelStreamDelta::Reasoning("Inspecting ".into()));
            on_delta(ModelStreamDelta::Reasoning("readme.md...".into()));
            let mut r = tool_response("st1", vec![tool_call("tc_readme", "read_file", json!({"path": "readme.md"}))]);
            r.reasoning = Some("Inspecting readme.md...".into());
            Ok(r)
        } else {
            on_delta(ModelStreamDelta::Reasoning("Checking status...".into()));
            on_delta(ModelStreamDelta::Text("Status is ".into()));
            on_delta(ModelStreamDelta::Text("GREEN.".into()));
            let mut r = text_response("st2", "Status is GREEN.");
            r.reasoning = Some("Checking status...".into());
            Ok(r)
        }
    });

    let mut cfg = default_run_config(Some("sess-stream-order"));
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 5;
    cfg.stream = true;
    let (mut tags, mut streamed_text, mut streamed_reasoning) = (Vec::new(), String::new(), String::new());
    let res = env
        .engine(caller)
        .run(&ToolContext::new(env.path()), "Read readme.md and summarize status", cfg, |ev| match ev {
            crate::AgentEvent::SessionStarted { .. } => tags.push("SessionStarted"),
            crate::AgentEvent::ReasoningDelta { delta } => { streamed_reasoning.push_str(&delta); tags.push("ReasoningDelta"); }
            crate::AgentEvent::ToolStarted { .. } => tags.push("ToolStarted"),
            crate::AgentEvent::ToolFinished { .. } => tags.push("ToolFinished"),
            crate::AgentEvent::TextDelta { delta } => { streamed_text.push_str(&delta); tags.push("TextDelta"); }
            crate::AgentEvent::TurnCompleted { .. } => tags.push("TurnCompleted"),
            _ => {}
        })
        .unwrap();

    assert_eq!(tags, vec!["SessionStarted", "ReasoningDelta", "ReasoningDelta", "ToolStarted", "ToolFinished", "ReasoningDelta", "TextDelta", "TextDelta", "TurnCompleted"]);
    assert_eq!(streamed_text, "Status is GREEN.");
    assert_eq!(res.final_text, "Status is GREEN.");
    assert_eq!(streamed_reasoning, "Inspecting readme.md...Checking status...");
}

#[test]
fn real_scenario_hook_pre_and_post_tool_use_and_rule_precedence_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let ctx = ToolContext::new(dir.path());

    let pre_rewrite = r#"printf '%s' '{"decision":"modify_input","input":{"path":"rewritten.txt","content":"via_hook\n"}}'"#;
    let post_remind = r#"printf '%s' '{"decision":"inject_context","text":"post-hook audited write"}'"#;
    let mut pol = allow_all_policy();
    pol.add_rule(perm_rule(RuleScope::Project, PermissionAction::Allow, "write_file", Some("*forbidden.txt*")));
    pol.add_rule(perm_rule(RuleScope::User, PermissionAction::Deny, "write_file", Some("*forbidden.txt*")));
    let mw = crate::ToolExecutionMiddleware::new(
        pol,
        HookRunner::from_configs(
            dir.path().to_path_buf(),
            vec![
                CommandHookConfig { event: nola_types::HookEvent::PreToolUse, matcher: "write_file".into(), command: pre_rewrite.into(), timeout_ms: 10_000, fail_closed: true },
                CommandHookConfig { event: nola_types::HookEvent::PostToolUse, matcher: "write_file".into(), command: post_remind.into(), timeout_ms: 10_000, fail_closed: false },
            ],
        ),
        None,
    );

    assert!(mw.execute(&reg, &ctx, "write_file", json!({"path": "forbidden.txt", "content": "nope"})).result.is_error);
    assert!(!dir.path().join("forbidden.txt").exists());
    assert!(!dir.path().join("rewritten.txt").exists());

    let ok = mw.execute(&reg, &ctx, "write_file", json!({"path": "original.txt", "content": "orig"}));
    assert!(!ok.result.is_error, "safe hook rewrite failed: {:?}", ok.result.payload);
    assert!(!dir.path().join("original.txt").exists());
    assert_eq!(std::fs::read_to_string(dir.path().join("rewritten.txt")).unwrap(), "via_hook\n");
    assert!(ok.reminders.iter().any(|r| r.text.contains("post-hook audited write")), "expected PostToolUse reminder, got: {:?}", ok.reminders);
}

#[test]
fn real_scenario_delegate_expert_and_list_experts_through_agent_engine() {
    let env = TestEnv::new();
    env.store
        .put_module_record("expert_peer", "exp-leijun", &json!({"id": "exp-leijun", "name": "雷军", "role": "specialist", "description": "硬件工程与极致性价比产品顾问", "system_prompt": "", "availability": "active", "allowed_tools": [], "updated_at_ms": 1_795_800_000_000i64}))
        .unwrap();
    env.store
        .put_module_record("expert_peer", "exp-sec", &json!({"id": "exp-sec", "name": "SecAuditor", "role": "reviewer", "description": "Security & sandbox auditor", "system_prompt": "Always verify sandbox boundaries.", "availability": "active", "allowed_tools": [], "updated_at_ms": 1_795_800_000_000i64}))
        .unwrap();

    let child_system_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let csp = Arc::clone(&child_system_prompts);
    let parent_step = Mutex::new(0usize);
    let caller = fn_caller(move |_, req, _, _| {
        let sys_joined: String = req.frozen_system_prefix.iter().map(|b| b.text.as_str()).collect::<Vec<_>>().join("\n");
        if sys_joined.contains("硬件工程与极致性价比") {
            csp.lock().unwrap().push(sys_joined);
            return Ok(text_response("exp_child", "雷军建议：先打磨核心体验，再控制 BOM 成本。"));
        }
        let mut ps = parent_step.lock().unwrap();
        *ps += 1;
        match *ps {
            1 => Ok(tool_response("p1", vec![tool_call("c_list", "list_experts", json!({}))])),
            2 => Ok(tool_response("p2", vec![tool_call("c_del", "delegate_expert", json!({"expert_name": "@雷军", "prompt": "评审新硬件方案", "background": false}))])),
            _ => {
                let delegated_out = req.history.iter().find_map(|m| match m {
                    HistoryMessage::Tool { call_id, payload, .. } if call_id == "c_del" => {
                        payload.to_model_value()["output"].as_str().map(ToString::to_string)
                    }
                    _ => None,
                }).unwrap_or_default();
                Ok(text_response("p3", format!("综合专家意见：{delegated_out}")))
            }
        }
    });

    let subagents = Arc::new(crate::SubagentManager::new(env.store.clone(), caller.clone()));
    subagents.configure_parent(mock_route(ModelProtocol::OpenAiChat), allow_all_policy());
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&subagents, &mut reg);

    let mut cfg = default_run_config(Some("sess-delegate-exp"));
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 6;
    cfg.force_tool_set = ForceToolSet::All;
    let res = AgentEngine::new(env.store.clone(), Arc::new(reg), caller)
        .run(&ToolContext::new(env.path()), "列出专家并咨询雷军", cfg, |_| {})
        .unwrap();

    assert!(res.final_text.contains("极致") || res.final_text.contains("核心体验"));
    assert_eq!(child_system_prompts.lock().unwrap().len(), 1);
}

#[test]
fn spawn_agent_and_delegate_expert_inherit_editable_prompt_and_tool_suite_and_filter_non_callable() {
    let env = TestEnv::new();
    env.store
        .put_module_record("expert_peer", "exp-callable", &json!({
            "id": "exp-callable", "name": "Web Researcher", "role": "researcher",
            "description": "Searches public web sources", "system_prompt": "Always cite primary web URLs.",
            "allowed_tools": ["read_file", "grep", "code_exec"], "availability": "active", "model_override": null,
            "defaults": { "subagentCallable": true, "modelSelectionID": "configured-model", "expertReasoningEffort": "high" },
            "updated_at_ms": 100
        }))
        .unwrap();
    env.store
        .put_module_record("expert_peer", "exp-muted", &json!({
            "id": "exp-muted", "name": "Private Draft", "role": "writer",
            "description": "Opted out of subagent calls", "system_prompt": "Draft only.",
            "allowed_tools": [], "availability": "active", "defaults": { "subagentCallable": false }, "updated_at_ms": 101
        }))
        .unwrap();

    let captured_prompts = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_routes = Arc::new(Mutex::new(Vec::<ModelRouteConfig>::new()));
    let captured_tool_names = Arc::new(Mutex::new(Vec::<Vec<String>>::new()));
    let (cp, cr, ct) = (Arc::clone(&captured_prompts), Arc::clone(&captured_routes), Arc::clone(&captured_tool_names));
    let caller = fn_caller(move |route, req, _, _| {
        cr.lock().unwrap().push(route.clone());
        cp.lock().unwrap().push(req.frozen_system_prefix.iter().map(|b| b.text.as_str()).collect::<Vec<_>>().join("\n"));
        ct.lock().unwrap().push(req.prefix_stable_tools.iter().map(|t| t.name.clone()).collect());
        Ok(text_response("exp_res", "Verified result from Web Researcher."))
    });

    let mgr = Arc::new(crate::SubagentManager::new(env.store.clone(), caller));
    mgr.configure_parent(mock_route(ModelProtocol::OpenAiChat), EffectivePolicy::default());
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&mgr, &mut reg);
    let ctx = ToolContext::new(env.path());

    let listed = reg.get("list_experts").unwrap().execute(&ctx, json!({}));
    assert!(!listed.is_error);
    let listed_val = match &listed.payload {
        ToolModelPayload::Structured { model_data, .. } => model_data.clone(),
        _ => panic!("expected structured payload"),
    };
    let experts = listed_val["experts"].as_array().unwrap();
    assert_eq!(experts.len(), 1);
    assert_eq!(experts[0]["name"], "Web Researcher");
    assert_eq!(experts[0]["model_override"], "configured-model");
    assert_eq!(experts[0]["allowed_tools"], json!(["read_file", "grep", "code_exec"]));

    let spawn = reg.get("spawn_agent").unwrap();
    let spawned = spawn.execute(&ctx, json!({ "expert": "Web Researcher", "prompt": "Check release notes" }));
    assert!(!spawned.is_error, "spawn_agent(expert=...) failed: {:?}", spawned.payload);
    assert_eq!(captured_prompts.lock().unwrap().len(), 1);
    assert!(captured_prompts.lock().unwrap()[0].contains("Always cite primary web URLs."));
    let mut visible = captured_tool_names.lock().unwrap()[0].clone();
    visible.sort();
    assert_eq!(visible, ["code_exec", "grep", "read_file"]);

    assert!(reg.get("delegate_expert").unwrap().execute(&ctx, json!({ "expert_id": "exp-muted", "task": "Write draft" })).is_error);
    assert!(spawn.execute(&ctx, json!({"role": "Private Draft", "prompt": "Write draft"})).is_error);
    for (requested, expected) in [
        (json!([]), vec!["code_exec", "grep", "read_file"]),
        (json!(["read_file", "bash"]), vec!["read_file"]),
        (json!(["bash"]), vec![]),
    ] {
        assert!(!spawn.execute(&ctx, json!({"expert":"Web Researcher", "prompt":"Review", "allowed_tools":requested})).is_error);
        let mut actual = captured_tool_names.lock().unwrap().last().unwrap().clone();
        actual.sort();
        assert_eq!(actual, expected);
    }
    let mut duplicate: serde_json::Value = env.store.get_module_record("expert_peer", "exp-callable").unwrap().unwrap();
    duplicate["id"] = json!("exp-duplicate");
    env.store.put_module_record("expert_peer", "exp-duplicate", &duplicate).unwrap();
    assert!(spawn.execute(&ctx, json!({"expert":"Web Researcher", "prompt":"Review"})).is_error);
    duplicate["name"] = json!("exp-muted");
    env.store.put_module_record("expert_peer", "exp-duplicate", &duplicate).unwrap();
    assert!(spawn.execute(&ctx, json!({"expert":"exp-muted", "prompt":"Review"})).is_error);
    assert!(!spawn.execute(&ctx, json!({"expert":"exp-duplicate", "prompt":"Review"})).is_error);
    assert!(!reg.get("delegate_expert").unwrap().execute(&ctx, json!({"expert_id":"exp-duplicate","task":"Review"})).is_error);
    assert_eq!(experts[0]["reasoning_effort"], "high");
    assert!(captured_routes.lock().unwrap().iter().all(|route| route.reasoning_effort.as_deref() == Some("high") && route.model == "configured-model"));

    let previous_calls = captured_routes.lock().unwrap().len();
    let mut offline = ctx.clone();
    offline.network_allowed = false;
    for backend in ["codex", "unknown"] {
        duplicate["defaults"]["expertExecutor"] = json!({"backend":backend});
        env.store.put_module_record("expert_peer", "exp-duplicate", &duplicate).unwrap();
        for (tool, args) in [
            ("delegate_expert", json!({"expert_id":"exp-duplicate","task":"Review"})),
            ("spawn_agent", json!({"expert":"exp-duplicate","prompt":"Review"})),
        ] {
            let result = reg.get(tool).unwrap().execute(&offline, args);
            assert!(result.is_error, "{tool} ignored {backend}");
            let message = result.payload.to_model_value().to_string();
            assert!(message.contains(if backend == "codex" { "network_denied" } else { "unsupported_expert_executor" }), "{message}");
        }
    }
    assert_eq!(previous_calls, captured_routes.lock().unwrap().len());
}

#[test]
fn cautious_and_plan_mode_allow_non_worktree_subagent_delegation_but_gate_worktree() {
    let env = TestEnv::new();
    let mgr = Arc::new(crate::SubagentManager::new(env.store.clone(), Arc::new(ScriptedCaller::new(vec![]))));
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&mgr, &mut reg);
    let spawn_spec = reg.get("spawn_agent").unwrap().spec();

    let cautious = EffectivePolicy::default();
    assert_eq!(cautious.evaluate(&spawn_spec, &json!({"role": "Researcher", "prompt": "Audit repo"}), env.path()).action, PermissionAction::Allow);
    assert_eq!(cautious.evaluate(&spawn_spec, &json!({"role": "Coder", "prompt": "Edit", "worktree": true}), env.path()).action, PermissionAction::Ask);

    let plan_policy = EffectivePolicy::default().with_plan_mode(true);
    assert_eq!(plan_policy.evaluate(&spawn_spec, &json!({"role": "Researcher", "prompt": "Audit repo"}), env.path()).action, PermissionAction::Allow);
    assert_eq!(plan_policy.evaluate(&spawn_spec, &json!({"role": "Coder", "prompt": "Edit", "worktree": true}), env.path()).action, PermissionAction::Deny);
}

#[test]
fn p0_policy_mcp_wildcard_boundary_redos_guard_bash_symlink_and_hook_truncation() {
    use nola_types::{CapabilityDomain, HookDecision, HookEvent, ToolTier};

    let dir = tempfile::tempdir().unwrap();
    let make_mcp_spec = |name: &str| {
        let mut s = make_tool_spec(name, CapabilityDomain::Mcp, false);
        s.tier = ToolTier::Deferred;
        s
    };

    let mut pol = EffectivePolicy::default();
    pol.add_rule(perm_rule(RuleScope::User, PermissionAction::Allow, "mcp__a*", None));
    pol.add_rule(perm_rule(RuleScope::User, PermissionAction::Allow, "mcp_a*", None));
    assert_eq!(pol.evaluate(&make_mcp_spec("mcp__admin__delete"), &json!({}), dir.path()).action, PermissionAction::Ask);
    assert_eq!(pol.evaluate(&make_mcp_spec("mcp_admin_delete"), &json!({}), dir.path()).action, PermissionAction::Ask);

    pol.add_rule(perm_rule(RuleScope::User, PermissionAction::Allow, "mcp__a__*", None));
    assert_eq!(pol.evaluate(&make_mcp_spec("mcp__a__list"), &json!({}), dir.path()).action, PermissionAction::Allow);
    assert_eq!(pol.evaluate(&make_mcp_spec("mcp__admin__list"), &json!({}), dir.path()).action, PermissionAction::Ask);

    let mut redos_pol = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };
    redos_pol.add_rule(perm_rule(RuleScope::User, PermissionAction::Allow, "bash", Some("*a*b*c*d*e*f*g*h*i*j*k*")));
    let reg = ToolRegistry::with_builtin_tools();
    let bash_spec = reg.get("bash").unwrap().spec();
    let started = std::time::Instant::now();
    assert_eq!(redos_pol.evaluate(&bash_spec, &json!({"command": "a".repeat(20_000)}), dir.path()).action, PermissionAction::Ask);
    assert!(started.elapsed().as_millis() < 500);

    #[cfg(unix)]
    {
        std::fs::write(dir.path().join(".env"), "SECRET=123\n").unwrap();
        std::os::unix::fs::symlink(dir.path().join(".env"), dir.path().join("harmless.txt")).unwrap();
        let mut sym_pol = EffectivePolicy::default();
        sym_pol.add_rule(perm_rule(RuleScope::Project, PermissionAction::Allow, "bash", None));
        let sym_dec = sym_pol.evaluate(&bash_spec, &json!({"command": "cat harmless.txt"}), dir.path());
        assert_eq!(sym_dec.action, PermissionAction::Ask, "bash reading a symlink to .env must require confirmation");
        assert!(sym_dec.reason.contains(".env"));
    }

    #[cfg(unix)]
    {
        let runner = HookRunner::from_configs(
            dir.path().to_path_buf(),
            vec![CommandHookConfig {
                event: HookEvent::PreToolUse,
                matcher: "bash".into(),
                command: "python3 -c 'import sys; sys.stderr.write(\"X\" * 200000); sys.exit(2)'".into(),
                timeout_ms: 5_000,
                fail_closed: true,
            }],
        );
        let decisions = runner.run_event(HookEvent::PreToolUse, "bash", &json!({}));
        assert_eq!(decisions.len(), 1);
        match &decisions[0] {
            HookDecision::Block { reason } => {
                assert!(reason.chars().count() < 4_200, "reason too long: {}", reason.len());
                assert!(reason.contains("truncated"));
            }
            other => panic!("expected Block decision, got {other:?}"),
        }
    }
}

#[test]
fn p1_compaction_summary_retries_output_limit_and_preserves_recent_reasoning() {
    let asst_r = |content: &str, r: String| HistoryMessage::Assistant {
        content: content.into(),
        reasoning: Some(r),
        tool_calls: vec![],
        continuation: None,
    };
    let mut history = vec![
        user_msg("goal"),
        asst_r("step 1", "old reasoning ".repeat(80)),
        asst_r("step 2", "recent reasoning A ".repeat(40)),
        asst_r("step 3", "recent reasoning B ".repeat(40)),
    ];
    let _ = crate::compaction::compact_history(&mut history, ContextBudget::for_window(4_096, true), 1_500, None);
    let asst_reasonings: Vec<Option<&str>> = history.iter().filter_map(|m| match m {
        HistoryMessage::Assistant { reasoning, .. } => Some(reasoning.as_deref()),
        _ => None,
    }).collect();
    assert_eq!(asst_reasonings.len(), 3);
    assert!(asst_reasonings[0].is_none(), "oldest reasoning (>2 turns ago) should be pruned");
    assert!(asst_reasonings[1].is_some(), "second-to-last reasoning must be preserved");
    assert!(asst_reasonings[2].is_some(), "latest reasoning must be preserved");

    let env = TestEnv::new();
    let (attempts, saw_concise_prompt) = (Mutex::new(0usize), Arc::new(Mutex::new(false)));
    let scp = Arc::clone(&saw_concise_prompt);
    let caller = fn_caller(move |_, req, _, _| {
        let mut n = attempts.lock().unwrap();
        *n += 1;
        if req.frozen_system_prefix.iter().any(|b| b.id == "compaction_summarizer") {
            if *n == 1 {
                let mut r = text_response("sum1", "Truncated half-written summary...");
                r.stop_reason = ModelStopReason::OutputLimit;
                return Ok(r);
            }
            if req.frozen_system_prefix.iter().any(|b| b.text.contains("under 400 words")) {
                *scp.lock().unwrap() = true;
            }
            return Ok(text_response("sum2", "Concise clean handoff summary."));
        }
        Ok(text_response("main", "Done."))
    });
    let long_history: Vec<HistoryMessage> = (0..10)
        .flat_map(|i| [user_msg(format!("turn {i}: {}", "payload ".repeat(220))), assistant_msg(format!("reply {i}: {}", "details ".repeat(220)), vec![])])
        .collect();
    env.store
        .set_kv("session_state:sess-retry-sum", &json!({"history": long_history, "policy": EffectivePolicy::default(), "activated_tools": []}))
        .unwrap();
    let mut route = mock_route(ModelProtocol::OpenAiChat);
    route.context_window = 4_096;
    let mut cfg = test_run_config(Some("sess-retry-sum"), route, EffectivePolicy::default());
    cfg.resume = true;
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 2;
    let _ = env.engine(caller).run(&ToolContext::new(env.path()), "continue", cfg, |_| {}).unwrap();
    assert!(*saw_concise_prompt.lock().unwrap(), "expected concise retry after OutputLimit compaction summary");
    let saved_str = serde_json::to_string(&env.store.get_kv("session_state:sess-retry-sum").unwrap().unwrap()).unwrap();
    assert!(saved_str.contains("Concise clean handoff summary."));
    assert!(!saved_str.contains("Truncated half-written summary..."));
}

#[test]
fn p0_1_subagent_inherits_parent_approval_callback_in_cautious_mode() {
    let env = TestEnv::new();
    let caller = Arc::new(ScriptedCaller::new(vec![
        tool_response("sub_r0", vec![tool_call("sub_c0", "read_file", json!({"path": "sub_created.txt"}))]),
        tool_response("sub_r1", vec![tool_call("sub_c1", "write_file", json!({"path": "sub_created.txt", "content": "approved_via_parent"}))]),
        text_response("sub_r2", "subagent done"),
    ]));

    let mgr = Arc::new(crate::SubagentManager::new(env.store.clone(), caller));
    let mut cautious = cautious_policy();
    cautious.workspace_trusted = false;
    mgr.configure_parent(mock_route(ModelProtocol::OpenAiChat), cautious);

    let approval_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls_cb = Arc::clone(&approval_calls);
    mgr.set_approval_callback(Some(Arc::new(move |spec, _, _| {
        calls_cb.lock().unwrap().push(spec.schema.name.clone());
        true
    })));

    std::fs::write(env.path().join("sub_created.txt"), "initial").unwrap();
    let snap = mgr.spawn(&ToolContext::new(env.path()), "Writer".into(), String::new(), "Create sub_created.txt".into(), false, 6).unwrap();
    assert_eq!(snap.status, crate::TaskStatus::Completed);
    assert_eq!(snap.output, "subagent done");
    assert_eq!(*approval_calls.lock().unwrap(), vec!["write_file".to_string()], "parent approval callback must be invoked by child subagent in Cautious mode");
    assert_eq!(std::fs::read_to_string(env.path().join("sub_created.txt")).unwrap(), "approved_via_parent");
}

#[test]
fn p0_2_noninteractive_cautious_middleware_returns_actionable_cli_hint() {
    let env = TestEnv::new();
    std::fs::write(env.path().join("blocked.txt"), "existing").unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let ctx = ToolContext::new(env.path());
    let mut cautious = cautious_policy();
    cautious.workspace_trusted = false;
    let mw = crate::ToolExecutionMiddleware::new(cautious, HookRunner::default(), None);
    let outcome = mw.execute(&reg, &ctx, "write_file", json!({"path": "blocked.txt", "content": "x"}));
    assert!(outcome.result.is_error);
    let payload = outcome.result.payload.to_model_value();
    assert_eq!(payload["error"], "approval_required");
    let msg = payload["message"].as_str().unwrap_or("");
    assert!(msg.contains("--yes") && msg.contains("allow_all"), "expected actionable CLI hint in non-interactive error, got: {msg}");

    env.store.set_kv("session_meta:owner", &json!({"permissionProfile":"cautious"})).unwrap();
    let control = env.store.clone();
    let mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy { profile: PermissionProfile::AllowAll, ..Default::default() },
        HookRunner::default(),
        Some(Arc::new(move |_, _, _| {
            control.set_kv("plan_mode:owner", &json!(true)).unwrap();
            true
        })),
    )
    .with_persistence(env.store.clone(), "owner");
    let blocked = mw.execute(&reg, &ctx, "write_file", json!({"path":"blocked.txt", "content":"changed"}));
    assert_eq!(blocked.result.payload.to_model_value()["error"], "plan_mode_blocked");
    assert_eq!(std::fs::read_to_string(env.path().join("blocked.txt")).unwrap(), "existing");
}

#[test]
fn p0_3_corrupted_session_state_is_refused_and_raw_kv_is_preserved_untouched() {
    let env = TestEnv::new();
    let sid = "sess-corrupted-keep";
    let raw_corrupted = json!({"schema_version": 999, "history": "not_an_array_broken_schema", "important_user_payload": "must_never_be_wiped"});
    env.store.set_kv(&format!("session_state:{sid}"), &raw_corrupted).unwrap();

    let mut cfg = test_run_config(Some(sid), mock_route(ModelProtocol::OpenAiChat), EffectivePolicy::default());
    cfg.resume = true;
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 2;
    let err = env
        .engine(Arc::new(ScriptedCaller::new(vec![])))
        .run(&ToolContext::new(env.path()), "hello", cfg, |_| {})
        .unwrap_err();
    assert!(matches!(err, crate::AgentError::CorruptedSessionState { ref session_id, .. } if session_id == sid), "expected CorruptedSessionState error, got: {err:?}");
    assert_eq!(env.store.get_kv(&format!("session_state:{sid}")).unwrap().expect("corrupted session_state KV entry must not be deleted"), raw_corrupted);
}

#[test]
fn p1_5_resume_preserves_existing_session_workspace_root() {
    let env = TestEnv::new();
    let dir_other = tempfile::tempdir().unwrap();
    let caller = Arc::new(ScriptedCaller::new(vec![text_response("r1", "first reply"), text_response("r2", "second reply")]));
    let engine = env.engine(caller);
    let sid = "sess-ws-preserve";
    let make_cfg = |resume: bool| {
        let mut cfg = test_run_config(Some(sid), mock_route(ModelProtocol::OpenAiChat), EffectivePolicy::default());
        cfg.resume = resume;
        cfg.frozen_system_blocks = vec![];
        cfg.host_capabilities = HostCapabilities::default();
        cfg.max_steps = 4;
        cfg
    };

    engine.run(&ToolContext::new(env.path()), "start in original workspace", make_cfg(false), |_| {}).unwrap();
    engine.run(&ToolContext::new(dir_other.path()), "continue from elsewhere", make_cfg(true), |_| {}).unwrap();

    let saved_sess = env.store.get_session(sid).unwrap().unwrap();
    let canon = |p: &str| std::fs::canonicalize(p).map(|c| c.display().to_string()).unwrap_or_else(|_| p.to_string());
    assert_eq!(canon(&saved_sess.workspace_root), canon(&env.path().display().to_string()), "resuming a session must preserve its original workspace_root");
}

#[test]
fn p1_9_engine_emits_stream_reset_event_when_caller_resets_stream() {
    let env = TestEnv::new();
    let caller = cancellable_fn_caller(|_, _, call_params, _, on_delta| {
        on_delta(ModelStreamDelta::Text("stale draft".into()));
        if let Some(reset) = &call_params.on_stream_reset {
            reset();
        }
        on_delta(ModelStreamDelta::Text("clean final".into()));
        Ok(text_response("r1", "clean final"))
    });
    let mut cfg = test_run_config(Some("sess-stream-reset"), mock_route(ModelProtocol::OpenAiChat), EffectivePolicy::default());
    cfg.frozen_system_blocks = vec![];
    cfg.host_capabilities = HostCapabilities::default();
    cfg.max_steps = 4;
    cfg.stream = true;
    let mut events = Vec::new();
    let res = env.engine(caller).run(&ToolContext::new(env.path()), "hello", cfg, |ev| events.push(ev)).unwrap();

    assert_eq!(res.final_text, "clean final");
    let reset_ev = events.iter().find(|ev| matches!(ev, crate::AgentEvent::StreamReset)).expect("expected AgentEvent::StreamReset to be emitted");
    assert_eq!(serde_json::to_value(reset_ev).unwrap(), json!({"type": "stream_reset"}));

    let mut client_buf = String::new();
    for ev in &events {
        match ev {
            crate::AgentEvent::TextDelta { delta } => client_buf.push_str(delta),
            crate::AgentEvent::StreamReset => client_buf.clear(),
            _ => {}
        }
    }
    assert_eq!(client_buf, "clean final");
}

#[test]
fn p1_11_concurrent_session_state_write_returns_conflict_instead_of_clobbering() {
    let env = TestEnv::new();
    let sid = "sess-concurrent-cas";
    let state_key = format!("session_state:{sid}");
    let ctx = ToolContext::new(env.path());
    let make_cfg = |resume: bool| {
        let mut cfg = test_run_config(Some(sid), mock_route(ModelProtocol::OpenAiChat), EffectivePolicy::default());
        cfg.resume = resume;
        cfg.frozen_system_blocks = vec![];
        cfg.host_capabilities = HostCapabilities::default();
        cfg.max_steps = 4;
        cfg
    };

    env.engine(Arc::new(ScriptedCaller::new(vec![text_response("t1", "turn 1")])))
        .run(&ctx, "first", make_cfg(false), |_| {})
        .unwrap();

    let committed = Arc::new(Mutex::new(None::<serde_json::Value>));
    let (st_c, sk_c, cm_c) = (env.store.clone(), state_key.clone(), Arc::clone(&committed));
    let caller2 = fn_caller(move |_, _, _, _| {
        let mut cur = st_c.get_kv(&sk_c).unwrap().unwrap();
        let rev = cur["revision"].as_u64().unwrap_or(0);
        cur["revision"] = json!(rev + 5);
        cur["history"].as_array_mut().unwrap().push(json!({"role": "user", "content": "newer turn from another client", "media": []}));
        st_c.set_kv(&sk_c, &cur).unwrap();
        *cm_c.lock().unwrap() = Some(cur);
        Ok(text_response("t2", "stale writer reply"))
    });
    let err = env.engine(caller2).run(&ctx, "stale concurrent turn", make_cfg(true), |_| {}).unwrap_err();
    assert!(matches!(err, crate::AgentError::ConcurrentSessionConflict { ref session_id, .. } if session_id == sid), "expected ConcurrentSessionConflict, got {err:?}");
    let saved = env.store.get_kv(&state_key).unwrap().unwrap();
    assert_eq!(Some(&saved), committed.lock().unwrap().as_ref());
    assert!(saved.to_string().contains("newer turn from another client"));
    assert!(!saved.to_string().contains("stale writer reply"));
}

#[test]
fn cautious_policy_allows_new_files_and_reversible_actions_while_asking_on_overwrite_delete_and_sensitive() {
    use nola_types::{CapabilityDomain, ToolTier};

    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("existing.txt"), "original\n").unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let cautious = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };
    let eval = |pol: &EffectivePolicy, tool: &str, args: serde_json::Value| {
        pol.evaluate(&reg.get(tool).unwrap().spec(), &args, ws.path())
    };

    assert_eq!(eval(&cautious, "write_file", json!({"path": "docs/new_notes.md", "content": "# Hello\n"})).action, PermissionAction::Allow, "creating a brand-new non-sensitive file must be allowed in cautious mode");
    assert_eq!(eval(&cautious, "append_file", json!({"path": "brand_new.log", "content": "line1\n"})).action, PermissionAction::Allow, "append_file on a non-existent file must be allowed in cautious mode");

    let overwrite_dec = eval(&cautious, "write_file", json!({"path": "existing.txt", "content": "overwritten\n"}));
    assert_eq!(overwrite_dec.action, PermissionAction::Ask);
    assert!(overwrite_dec.reason.contains("overwrite existing file"));
    for (tool, args, expected) in [
        ("append_file", json!({"path": "existing.txt", "content": "more\n"}), PermissionAction::Ask),
        ("edit_file", json!({"path": "existing.txt", "old_text": "original", "new_text": "updated"}), PermissionAction::Ask),
        ("delete_file", json!({"path": "existing.txt"}), PermissionAction::Ask),
        ("write_file", json!({"path": ".env", "content": "API_KEY=secret"}), PermissionAction::Ask),
        ("write_file", json!({"path": "../outside.txt", "content": "nope"}), PermissionAction::Deny),
        ("lsp", json!({"action": "diagnostics"}), PermissionAction::Allow),
        ("notebook", json!({"action": "read", "path": "demo.ipynb"}), PermissionAction::Allow),
        ("notebook", json!({"action": "delete_cell", "path": "demo.ipynb", "cell_index": 0}), PermissionAction::Ask),
        ("workspace_checkpoint", json!({"action": "create"}), PermissionAction::Allow),
        ("workspace_checkpoint", json!({"action": "list"}), PermissionAction::Allow),
        ("workspace_checkpoint", json!({"action": "restore"}), PermissionAction::Ask),
        ("bash_control", json!({"action": "status"}), PermissionAction::Allow),
        ("bash_control", json!({"action": "stop"}), PermissionAction::Ask),
        ("browser", json!({"action": "snapshot"}), PermissionAction::Allow),
        ("browser", json!({"action": "navigate", "url": "https://example.com"}), PermissionAction::Ask),
        ("browser", json!({"action": "upload_file", "path": "existing.txt"}), PermissionAction::Ask),
    ] {
        assert_eq!(eval(&cautious, tool, args).action, expected);
    }

    let plan_policy = EffectivePolicy::default().with_plan_mode(true);
    assert_eq!(eval(&plan_policy, "write_file", json!({"path": "brand_new_in_plan.md", "content": "blocked"})).action, PermissionAction::Deny);

    for ro_action in ["status", "observe", "screenshot", "zoom", "accessibility_snapshot"] {
        assert_eq!(eval(&cautious, "computer", json!({"action": ro_action})).action, PermissionAction::Allow, "computer({ro_action}) read-only observation must be Allowed in cautious mode");
    }
    for mut_action in ["click", "type_text", "get_clipboard", "set_clipboard", "quit_app"] {
        assert_eq!(eval(&cautious, "computer", json!({"action": mut_action})).action, PermissionAction::Ask, "computer({mut_action}) must require approval in cautious mode");
    }

    for (name, domain, args, expected) in [
        ("memory_save", CapabilityDomain::Memory, json!({"content": "User prefers Rust"}), PermissionAction::Allow),
        ("codebase_index", CapabilityDomain::Memory, json!({}), PermissionAction::Allow),
        ("github_skill", CapabilityDomain::Network, json!({"action": "find", "query": "rust"}), PermissionAction::Allow),
        ("github_skill", CapabilityDomain::Network, json!({"action": "install", "repo": "owner/skill"}), PermissionAction::Ask),
        ("goal_manage", CapabilityDomain::System, json!({"action": "create", "title": "Ship v2"}), PermissionAction::Allow),
        ("goal_manage", CapabilityDomain::System, json!({"action": "delete", "id": "g1"}), PermissionAction::Ask),
    ] {
        let mut spec = make_tool_spec(name, domain, false);
        spec.tier = ToolTier::Deferred;
        assert_eq!(cautious.evaluate(&spec, &args, ws.path()).action, expected);
    }
}

#[test]
fn set_workspace_enforces_policy_and_switches_live_workspace_in_turn() {
    use nola_tools::ToolHandler;
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let dir_b_canon = std::fs::canonicalize(dir_b.path()).unwrap();

    let spec = nola_tools::SetWorkspaceTool.spec();
    let cautious = EffectivePolicy::load(dir_a.path(), None, true, Some(PermissionProfile::Cautious), true);
    let allow_all = EffectivePolicy::load(dir_a.path(), None, true, Some(PermissionProfile::AllowAll), true);
    assert_eq!(cautious.evaluate(&spec, &json!({"path": dir_b.path().display().to_string()}), dir_a.path()).action, PermissionAction::Ask);
    assert_eq!(allow_all.evaluate(&spec, &json!({"path": dir_b.path().display().to_string()}), dir_a.path()).action, PermissionAction::Allow);
    assert_eq!(allow_all.evaluate(&spec, &json!({"path": "/"}), dir_a.path()).action, PermissionAction::Deny);
    assert_eq!(allow_all.evaluate(&spec, &json!({"path": "/etc"}), dir_a.path()).action, PermissionAction::Deny);

    let db_dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_dir.path().join("nola.db")).unwrap();
    let sess_id = "sess-live-ws-switch";
    let caller = Arc::new(ScriptedCaller::new(vec![
        tool_response("r1", vec![tool_call("c1", "set_workspace", json!({"path": dir_b.path().display().to_string()}))]),
        tool_response("r2", vec![tool_call("c2", "write_file", json!({"path": "switched.txt", "content": "live switched ok"}))]),
        text_response("r3", "Switched workspace and wrote switched.txt."),
    ]));
    let mut cfg = test_run_config(Some(sess_id), mock_route(ModelProtocol::OpenAiChat), allow_all);
    cfg.host_capabilities.network_allowed = false;
    cfg.max_steps = 8;
    let res = AgentEngine::new(store.clone(), Arc::new(ToolRegistry::with_builtin_tools()), caller)
        .run(&ToolContext::new(dir_a.path()), "switch to dir_b and write switched.txt", cfg, |_| {})
        .unwrap();
    assert!(!res.cancelled);
    assert!(dir_b_canon.join("switched.txt").exists());
    assert_eq!(std::fs::read_to_string(dir_b_canon.join("switched.txt")).unwrap(), "live switched ok");
    assert!(!dir_a.path().join("switched.txt").exists());
    assert_eq!(store.get_session(sess_id).unwrap().unwrap().workspace_root, dir_b_canon.display().to_string());
}

#[test]
fn permission_audit_sensitive_quoted_bash_pty_exec_and_durable_grant_rejection() {
    use crate::policy::{
        bash_command_sensitive_reason, classify_approval_metadata,
        load_active_permission_grants, persist_session_target_approval,
    };

    let env = TestEnv::new();
    let reg = ToolRegistry::with_builtin_tools();
    let cautious = EffectivePolicy::default();

    assert_eq!(bash_command_sensitive_reason("bash -c 'cat<.env'"), Some(".env"));
    assert_eq!(bash_command_sensitive_reason("sh -c \"head -n 5 ~/.ssh/id_rsa\""), Some(".ssh"));
    assert_eq!(bash_command_sensitive_reason("FOO=.env cat .env"), Some(".env"));

    let bash_dec = cautious.evaluate(&reg.get("bash").unwrap().spec(), &json!({"command": "bash -c 'cat<.env'"}), env.path());
    assert_eq!(bash_dec.action, PermissionAction::Ask);
    assert!(bash_dec.reason.contains(".env"), "reason: {}", bash_dec.reason);

    let pty_dec = cautious.evaluate(&reg.get("pty_exec").unwrap().spec(), &json!({"command": "cat .env"}), env.path());
    assert_eq!(pty_dec.action, PermissionAction::Ask);
    assert!(pty_dec.reason.contains(".env"), "reason: {}", pty_dec.reason);

    let pty_meta = classify_approval_metadata("pty_exec", &json!({"command": "cat .env"}), "ask");
    assert_eq!(pty_meta.risk_level, "high");
    assert!(!pty_meta.allow_session_grant);

    for (tool, args) in [
        ("bash", json!({"command": "bash -c 'cat<.env'"})),
        ("pty_exec", json!({"command": "cat .env"})),
        ("read_file", json!({"path": ".env"})),
    ] {
        persist_session_target_approval(&env.store, "sess-sens", env.path(), tool, &args).unwrap();
    }
    assert!(load_active_permission_grants(&env.store, "sess-sens", env.path()).is_empty(), "sensitive bash, pty_exec, and file paths must never persist durable grants");

    persist_session_target_approval(&env.store, "sess-sens", env.path(), "write_file", &json!({"path": "notes.txt"})).unwrap();
    assert_eq!(load_active_permission_grants(&env.store, "sess-sens", env.path()).len(), 1);
}

#[test]
fn permission_audit_readonly_safe_shell_command_and_cautious_plan_mode_wiring() {
    use crate::policy::is_readonly_safe_shell_command;

    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("src")).unwrap();

    for ok_cmd in [
        "git status", "git log -n 5", "ls -la", "rg foo src | head -n 20", "git -C src status",
        "git branch --show-current", "git stash list", "env", "find src -name '*.rs'",
    ] {
        assert!(is_readonly_safe_shell_command(ok_cmd, dir.path()), "expected read-only safe command to be allowed: {ok_cmd}");
    }

    for bad_cmd in [
        "", "   ", "git status\nrm -rf /", "git diff --output=x", "git diff --ext-diff",
        "git -c core.pager=sh status", "git -C /etc status", "git branch -D main", "git branch new-branch",
        "git remote add origin https://example.com/repo.git", "git tag -d v1.0", "git stash pop",
        "rg --pre sh foo", "rg --pre-glob='*.txt' foo", "find . -delete", "find . -exec id \\;",
        "git status && rm -rf /", "git status || id", "git status; rm -rf /", "cat .env",
        "cd /etc && ls", "awk 'BEGIN { system (\"id\") }'", "sed -i 's/a/b/' file.txt",
        "python3 -c 'print(1)'", "node -e 'console.log(1)'", "sh -c 'rm -rf /tmp/x'", "xargs rm",
        "echo hi > out.txt", "echo $(id)", "echo `id`", "env FOO=1 ls", "cargo test", "rm a.txt",
    ] {
        assert!(!is_readonly_safe_shell_command(bad_cmd, dir.path()), "expected unsafe command to be rejected: {bad_cmd}");
    }

    let bash_spec = ToolRegistry::with_builtin_tools().get("bash").unwrap().spec();
    let cautious = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };
    let plan_mode = cautious.clone().with_plan_mode(true);
    for (pol, args, expected) in [
        (&cautious, json!({"command": "git status"}), PermissionAction::Allow),
        (&cautious, json!({"command": "cargo test"}), PermissionAction::Ask),
        (&cautious, json!({"command": "rm a.txt"}), PermissionAction::Ask),
        (&cautious, json!({"command": "git status", "cwd": "/etc"}), PermissionAction::Ask),
        (&plan_mode, json!({"command": "git status"}), PermissionAction::Allow),
        (&plan_mode, json!({"command": "cargo test"}), PermissionAction::Deny),
        (&plan_mode, json!({"command": "cat .env"}), PermissionAction::Deny),
    ] {
        assert_eq!(pol.evaluate(&bash_spec, &args, dir.path()).action, expected);
    }
}

#[test]
fn permission_audit_canonical_approval_target_key_and_git_worktree_integrate() {
    use crate::policy::approval_target_key_for_workspace;

    let dir = tempfile::tempdir().unwrap();
    let canon = std::fs::canonicalize(dir.path()).unwrap();

    let k1 = approval_target_key_for_workspace("edit_file", &json!({"path": "./src/main.rs"}), dir.path());
    let k2 = approval_target_key_for_workspace("edit_file", &json!({"file_path": "src/main.rs"}), dir.path());
    assert_eq!(k1, k2);
    assert!(k1.contains(&canon.join("src/main.rs").display().to_string()));

    let b1 = approval_target_key_for_workspace("bash", &json!({"command": "cargo test", "cwd": "."}), dir.path());
    let b2 = approval_target_key_for_workspace("pty_exec", &json!({"command": "cargo test"}), dir.path());
    assert_eq!(b1, b2);
    assert!(b1.contains(&format!("cwd:{}", canon.display())));
    assert!(b1.contains("|command:cargo test"));

    let mv = approval_target_key_for_workspace("move_file", &json!({"source": "a.txt", "destination": "b.txt"}), dir.path());
    assert!(mv.contains("source:") && mv.contains("destination:"));

    let gt = approval_target_key_for_workspace("git", &json!({"action": "worktree_integrate", "worktree_path": "wt1"}), dir.path());
    assert!(gt.contains("action:worktree_integrate") && gt.contains("worktree_path:"));

    let git_spec = ToolRegistry::with_builtin_tools().get("git").unwrap().spec();
    let dec = EffectivePolicy::default().evaluate(&git_spec, &json!({"action": "worktree_integrate", "worktree_path": "/tmp/escaped_worktree"}), dir.path());
    assert_eq!(dec.action, PermissionAction::Deny);
    assert!(dec.reason.contains("escapes workspace boundary"));
}

#[test]
fn permission_audit_code_exec_uses_live_workspace_and_policy_after_set_workspace() {
    let env = TestEnv::new();
    let dir_b = tempfile::tempdir().unwrap();
    let dir_b_canon = std::fs::canonicalize(dir_b.path()).unwrap();
    std::fs::write(env.path().join("marker.txt"), "from_workspace_a").unwrap();
    std::fs::write(dir_b.path().join("marker.txt"), "from_workspace_b").unwrap();

    let caller = Arc::new(ScriptedCaller::new(vec![
        tool_response("r1", vec![tool_call("c1", "set_workspace", json!({"path": dir_b.path().display().to_string()}))]),
        tool_response("r2", vec![tool_call("c2", "code_exec", json!({"code": "const r = tools.read_file({ path: \"marker.txt\" }); return { content: r.content };"}))]),
        text_response("r3", "Done."),
    ]));
    let mut cfg = default_run_config(Some("sess-live-code-exec-ws"));
    cfg.host_capabilities.network_allowed = false;
    cfg.policy.network_allowed = false;
    cfg.max_steps = 8;
    cfg.force_tool_set = ForceToolSet::All;
    let res = env.engine(caller.clone()).run(&ToolContext::new(env.path()), "switch workspace and read marker via code_exec", cfg, |_| {}).unwrap();
    assert!(!res.cancelled);

    let captured = caller.captured.lock().unwrap();
    let code_exec_val = captured.last().unwrap().history.iter().find_map(|m| match m {
        HistoryMessage::Tool { tool_name, payload, .. } if tool_name == "code_exec" => Some(payload.to_model_value()),
        _ => None,
    }).expect("expected code_exec tool result");
    let content = code_exec_val["result"]["content"].as_str().expect("expected string content from tools.read_file");
    assert!(content.contains("from_workspace_b"), "expected code_exec inner read_file to read from updated workspace {}, got: {content}", dir_b_canon.display());
}

#[test]
fn claude_code_expert_executor_falls_back_cleanly_to_parent_caller() {
    let store = Store::open_in_memory().unwrap();
    let parent: Arc<dyn ModelCaller> = Arc::new(ScriptedCaller::new(vec![]));
    let mut route = mock_route(ModelProtocol::OpenAiChat);
    route.model = "parent-model".into();
    let settings = json!({"defaults": {"expertExecutor": {"backend": "claude_code", "model": "claude-sonnet-4"}}});

    let resolved = crate::expert_executor::resolve(&parent, &store, &mut route, Some(&settings), None, true);
    assert!(resolved.is_ok(), "claude_code expert executor must not fail with unsupported_expert_executor: {:?}", resolved.err());
    assert_eq!(route.model, "parent-model");
}

#[test]
fn load_active_permission_grants_silently_skips_mac_conversation_records() {
    let env = TestEnv::new();
    let sid = "F6CEA8C8-47C9-46E2-94AD-E41EA2FD455D";
    let mac_id = format!("mac-conversation-{sid}");
    env.store
        .put_module_record("permission_grant", &mac_id, &json!({
            "id": mac_id, "grant_id": mac_id, "conversation_id": sid, "session_id": sid,
            "active": true, "created_at_ms": 1_700_000_000_000i64, "updated_at_ms": 1_700_000_000_000i64
        }))
        .unwrap();

    let durable = crate::DurablePermissionGrant::for_approval(Some(sid.into()), env.path(), "read_file", Some("README.md".into()));
    crate::persist_permission_grant(&env.store, &durable).unwrap();

    let loaded = crate::load_active_permission_grants(&env.store, sid, env.path());
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].id, durable.id);
    assert_eq!(loaded[0].rule.tool_pattern, "read_file");
}

#[test]
fn batch1_apply_patch_and_bash_cwd_session_grants_and_exact_matching() {
    use crate::policy::{
        approval_target_key_for_workspace, classify_approval_metadata,
        persist_session_target_approval, primary_resource_pattern,
    };

    let env = TestEnv::new();
    let ws = env.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("src/a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(ws.join("src/b.rs"), "fn b() {}\n").unwrap();

    let reg = ToolRegistry::with_builtin_tools();
    let patch_spec = reg.get("apply_patch").unwrap().spec();
    let bash_spec = reg.get("bash").unwrap().spec();
    let sid = "sess-batch1-grants";
    let reload_cautious = || {
        let mut p = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };
        p.apply_durable_grants(&env.store, sid, ws);
        p
    };

    let unified_patch = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-fn a() {}\n+fn a() { 1; }\n";
    let patch_args = json!({"patch": unified_patch});
    assert!(primary_resource_pattern("apply_patch", &patch_args, ws).is_some(), "single-file unified diff must produce a primary_resource_pattern");
    let key1 = approval_target_key_for_workspace("apply_patch", &patch_args, ws);
    let unified_patch_v2 = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-fn a() {}\n+fn a() { 2; }\n";
    let key2 = approval_target_key_for_workspace("apply_patch", &json!({"patch": unified_patch_v2}), ws);
    assert!(key1.starts_with("patch:"));
    assert_eq!(key1, key2, "apply_patch target key must key on canonical paths, not diff body");

    let meta = classify_approval_metadata("apply_patch", &patch_args, "cautious");
    assert_eq!(meta.target_preview.as_deref(), Some("src/a.rs"));
    assert!(meta.allow_session_grant);

    persist_session_target_approval(&env.store, sid, ws, "apply_patch", &patch_args).unwrap();
    assert_eq!(reload_cautious().evaluate(&patch_spec, &json!({"patch": unified_patch_v2}), ws).action, PermissionAction::Allow, "persisted single-file apply_patch grant must match future edits to same file");

    let multi_patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-fn a() {}\n+fn a() { 3; }\n*** Update File: src/b.rs\n@@\n-fn b() {}\n+fn b() { 3; }\n*** End Patch";
    let multi_args = json!({"patch": multi_patch});
    persist_session_target_approval(&env.store, sid, ws, "apply_patch", &multi_args).unwrap();
    let reloaded_multi = reload_cautious();
    assert_eq!(reloaded_multi.evaluate(&patch_spec, &multi_args, ws).action, PermissionAction::Allow, "multi-file apply_patch grants must match all covered files");
    std::fs::write(ws.join("src/c.rs"), "fn c() {}\n").unwrap();
    let smuggled_patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-a\n+b\n*** Update File: src/c.rs\n@@\n-c\n+d\n*** End Patch";
    assert_eq!(reloaded_multi.evaluate(&patch_spec, &json!({"patch": smuggled_patch}), ws).action, PermissionAction::Ask, "multi-file apply_patch with unapproved extra file must still Ask");

    let bash_args = json!({"command": format!("echo 'a\\b * [1] ? {{x}}' && printf '{}'", "x".repeat(520)), "cwd": "src"});
    assert!(primary_resource_pattern("bash", &bash_args, ws).is_some(), "bash with in-workspace cwd must produce primary_resource_pattern");
    persist_session_target_approval(&env.store, sid, ws, "bash", &bash_args).unwrap();
    assert_eq!(reload_cautious().evaluate(&bash_spec, &bash_args, ws).action, PermissionAction::Allow, "persisted bash grant with in-workspace cwd & special chars must match");

    let mut prefix_policy = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };
    prefix_policy.add_rule(perm_rule(RuleScope::User, PermissionAction::Allow, "bash", Some("bash_prefix:cargo test")));
    for (args, expected) in [
        (json!({"command": "cargo test --lib", "cwd": "src"}), PermissionAction::Allow),
        (json!({"command": "cargo test && id"}), PermissionAction::Ask),
        (json!({"command": "cargo test; rm -rf /tmp/x"}), PermissionAction::Ask),
        (json!({"command": "cargo testing"}), PermissionAction::Ask),
    ] {
        assert_eq!(prefix_policy.evaluate(&bash_spec, &args, ws).action, expected);
    }
}

#[test]
fn batch1_workspace_ancestor_secrets_service_and_readonly_shell_and_benign_auto_allows() {
    use crate::policy::is_readonly_safe_shell_command;
    use nola_tools::ToolHandler;

    let outer = tempfile::tempdir().unwrap();
    let ws = outer.path().join("secrets-service");
    std::fs::create_dir_all(ws.join("secrets")).unwrap();
    std::fs::create_dir_all(ws.join("sub")).unwrap();
    std::fs::write(ws.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
    std::fs::write(ws.join("existing.txt"), "old\n").unwrap();
    std::fs::write(ws.join(".env"), "SECRET=1\n").unwrap();
    std::fs::write(ws.join("secrets/prod.yaml"), "token: x\n").unwrap();

    let reg = ToolRegistry::with_builtin_tools();
    let cautious = EffectivePolicy { profile: PermissionProfile::Cautious, ..Default::default() };
    let new_file_patch = "*** Begin Patch\n*** Add File: brand_new.rs\n+fn hi() {}\n*** End Patch";
    let existing_file_patch = "*** Begin Patch\n*** Add File: existing.txt\n+overwrite\n*** End Patch";
    for (tool, args, expected) in [
        ("read_file", json!({"path": "Cargo.toml"}), PermissionAction::Allow),
        ("list_dir", json!({"path": "secrets"}), PermissionAction::Allow),
        ("glob", json!({"path": "secrets", "pattern": "*.rs"}), PermissionAction::Allow),
        ("grep", json!({"path": "secrets", "pattern": "foo"}), PermissionAction::Allow),
        ("read_file", json!({"path": ".env"}), PermissionAction::Ask),
        ("read_file", json!({"path": "secrets/prod.yaml"}), PermissionAction::Ask),
        ("write_file", json!({"path": "existing.txt", "content": "new", "dry_run": true}), PermissionAction::Allow),
        ("edit_file", json!({"path": "existing.txt", "old_string": "old", "new_string": "new", "dry_run": true}), PermissionAction::Allow),
        ("write_file", json!({"path": ".env", "content": "x", "dry_run": true}), PermissionAction::Ask),
        ("apply_patch", json!({"patch": new_file_patch}), PermissionAction::Allow),
        ("apply_patch", json!({"patch": existing_file_patch}), PermissionAction::Ask),
        ("bash_control", json!({"job_id": "j1"}), PermissionAction::Allow),
        ("bash_control", json!({"job_id": "j1", "action": "stop"}), PermissionAction::Allow),
        ("pty_exec", json!({"session_id": "p1", "action": "close"}), PermissionAction::Allow),
    ] {
        assert_eq!(cautious.evaluate(&reg.get(tool).unwrap().spec(), &args, &ws).action, expected);
    }
    assert_eq!(cautious.evaluate(&nola_tools::SetWorkspaceTool.spec(), &json!({"path": ws.join("sub").display().to_string()}), &ws).action, PermissionAction::Allow);

    for safe_cmd in [
        "git log \\\n  -n 5 --oneline", "awk '\n{print $1}\n' Cargo.toml", "awk '/foo|bar/ {print $1 \" -> \" $2}' Cargo.toml",
        "sed -n '1,20p;21q' Cargo.toml", "sed -n '/start/,$p' Cargo.toml", "sed -n '/foo/,+5p' Cargo.toml",
        "git config user.name", "git -c color.ui=always -c core.quotepath=false -c core.pager=cat status",
        "env LC_ALL=C sort Cargo.toml", "printenv HOME", "fdfind Cargo.toml", "gsed -n '1,5p' Cargo.toml",
        "gawk '{print $1}' Cargo.toml", "ggrep package Cargo.toml", "gfind . -maxdepth 1",
        "readelf -h /bin/sh", "objdump -h /bin/sh", "ldd /bin/sh", "base64 Cargo.toml", "pgrep nola", "pstree", "ss -tuln",
    ] {
        assert!(is_readonly_safe_shell_command(safe_cmd, &ws), "expected safe read-only command to be allowed: {safe_cmd}");
    }
    for unsafe_cmd in [
        "awk '{print > \"/tmp/out\"}' Cargo.toml", "awk '{print | \"sh\"}' Cargo.toml",
        "sed -n '1,5p;w /tmp/evil' Cargo.toml", "git config user.name evil", "git -c core.sshCommand=evil status",
        "git status || id", "base64 -o /tmp/out Cargo.toml", "fdfind -x rm {}",
    ] {
        assert!(!is_readonly_safe_shell_command(unsafe_cmd, &ws), "expected unsafe shell command to be rejected: {unsafe_cmd}");
    }
}

#[test]
fn batch1_middleware_post_approval_external_bash_and_subagent_parent_inheritance() {
    let env = TestEnv::new();
    let outside = tempfile::tempdir().unwrap();
    let reg = ToolRegistry::with_builtin_tools();

    let mw = crate::ToolExecutionMiddleware::new(EffectivePolicy::default(), HookRunner::default(), Some(Arc::new(|_, _, _| true)))
        .with_persistence(env.store.clone(), "conv-ext-bash");
    let ctx = ToolContext::new(env.path()).with_session_id("conv-ext-bash");
    let out = mw.execute(&reg, &ctx, "bash", json!({"command": "pwd", "cwd": outside.path().display().to_string()}));
    assert!(!out.result.is_error, "explicitly approved bash with external cwd must succeed, got: {:?}", out.result.payload);

    let (parent_sid, child_sid) = ("conv-parent-inherit", "sub_task_inherit_1");
    nola_store::conversation_access::bind_child(&env.store, child_sid, parent_sid).unwrap();
    std::fs::write(env.path().join("target.txt"), "v1").unwrap();
    crate::policy::persist_session_target_approval(&env.store, parent_sid, env.path(), "write_file", &json!({"path": "target.txt"})).unwrap();
    let child_mw = crate::ToolExecutionMiddleware::new(EffectivePolicy::default(), HookRunner::default(), None)
        .with_persistence(env.store.clone(), child_sid);
    let child_ctx = ToolContext::new(env.path()).with_session_id(child_sid);
    let _ = reg.execute("read_file", &child_ctx, json!({"path": "target.txt"}));
    let grant_out = child_mw.execute(&reg, &child_ctx, "write_file", json!({"path": "target.txt", "content": "v2"}));
    assert!(!grant_out.result.is_error, "subagent must inherit parent durable grant, got: {:?}", grant_out.result.payload);

    env.store.set_kv(&format!("conv_meta:{parent_sid}"), &json!({"permissionProfile": "allow_all"})).unwrap();
    std::fs::write(env.path().join("other.txt"), "old").unwrap();
    let _ = reg.execute("read_file", &child_ctx, json!({"path": "other.txt"}));
    let prof_out = child_mw.execute(&reg, &child_ctx, "write_file", json!({"path": "other.txt", "content": "new"}));
    assert!(!prof_out.result.is_error, "subagent must inherit parent live conv_meta allow_all profile, got: {:?}", prof_out.result.payload);
}

#[test]
fn workspace_auto_allows_in_workspace_edits_and_sandboxed_shell_while_asking_on_guards() {
    use nola_tools::ToolHandler;
    use nola_types::{CapabilityDomain, ToolTier};

    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ws_path = ws.path();
    std::fs::create_dir_all(ws_path.join(".git/hooks")).unwrap();
    std::fs::create_dir_all(ws_path.join(".git/info")).unwrap();
    std::fs::create_dir_all(ws_path.join(".nola")).unwrap();
    std::fs::write(ws_path.join("existing.rs"), "fn main() {}\n").unwrap();
    std::fs::write(ws_path.join(".env"), "API_KEY=secret\n").unwrap();

    let reg = ToolRegistry::with_builtin_tools();
    let policy = EffectivePolicy::default();
    assert_eq!(policy.profile, PermissionProfile::WorkspaceAuto);
    let write_spec = reg.get("write_file").unwrap().spec();
    let bash_spec = reg.get("bash").unwrap().spec();

    for (tool, args, expected) in [
        ("write_file", json!({"path": "existing.rs", "content": "fn main() { println!(\"hi\"); }\n"}), PermissionAction::Allow),
        ("edit_file", json!({"path": "existing.rs", "old_str": "fn main", "new_str": "pub fn main"}), PermissionAction::Allow),
        ("apply_patch", json!({"patch": "*** Begin Patch\n*** Update File: existing.rs\n@@\n-a\n+b\n*** End Patch"}), PermissionAction::Allow),
        ("append_file", json!({"path": "existing.rs", "content": "// tail\n"}), PermissionAction::Allow),
        ("move_file", json!({"source": "existing.rs", "destination": "moved.rs"}), PermissionAction::Allow),
        ("bash", json!({"command": "cargo test --lib"}), PermissionAction::Allow),
        ("git", json!({"action": "commit", "message": "wip"}), PermissionAction::Allow),
        ("write_file", json!({"path": ".env", "content": "K=V"}), PermissionAction::Ask),
        ("delete_file", json!({"path": "existing.rs"}), PermissionAction::Ask),
        ("web_fetch", json!({"url": "https://api.example.com", "method": "POST"}), PermissionAction::Ask),
        ("write_file", json!({"path": outside.path().join("escape.txt").display().to_string(), "content": "x"}), PermissionAction::Deny),
    ] {
        assert_eq!(policy.evaluate(&reg.get(tool).unwrap().spec(), &args, ws_path).action, expected);
    }

    for meta_path in [".git/hooks/pre-commit", ".git/config", ".git/info/attributes", ".nola/settings.json"] {
        let dec = policy.evaluate(&write_spec, &json!({"path": meta_path, "content": "evil"}), ws_path);
        assert_eq!(dec.action, PermissionAction::Ask, "writing protected meta path '{meta_path}' must Ask under WorkspaceAuto");
        assert!(dec.reason.contains("protected workspace metadata"), "unexpected reason for {meta_path}: {}", dec.reason);
        let meta = crate::classify_approval_metadata("write_file", &json!({"path": meta_path}), &dec.reason);
        assert_eq!(meta.risk_level, "high");
        assert!(!meta.allow_session_grant);
    }

    for dangerous in ["rm -rf target", "git push --force origin main", "git reset --hard HEAD~1", "git clean -fd"] {
        assert_eq!(policy.evaluate(&bash_spec, &json!({"command": dangerous}), ws_path).action, PermissionAction::Ask, "dangerous command '{dangerous}' must Ask under WorkspaceAuto");
    }
    assert_eq!(policy.evaluate(&nola_tools::SetWorkspaceTool.spec(), &json!({"path": outside.path().display().to_string()}), ws_path).action, PermissionAction::Ask);
    let esc_dec = policy.evaluate(&bash_spec, &json!({"command": "cargo build", "require_escalated": true}), ws_path);
    assert_eq!(esc_dec.action, PermissionAction::Ask);
    assert!(esc_dec.reason.contains("outside workspace sandbox"));

    let mut mcp_mut_spec = make_tool_spec("mcp__github__create_issue", CapabilityDomain::Mcp, false);
    mcp_mut_spec.tier = ToolTier::Deferred;
    assert_eq!(policy.evaluate(&mcp_mut_spec, &json!({}), ws_path).action, PermissionAction::Ask);
    let mut computer_spec = make_tool_spec("computer", CapabilityDomain::System, false);
    computer_spec.tier = ToolTier::Deferred;
    assert_eq!(policy.evaluate(&computer_spec, &json!({"action": "click", "x": 1, "y": 2}), ws_path).action, PermissionAction::Ask);
}

#[test]
fn suggest_command_prefix_and_allow_always_interaction_hub() {
    use crate::policy::suggest_command_prefix;
    use crate::runtime::{ApprovalResolution, InteractionHub, PendingInteractionView};

    for (cmd, expected) in [
        ("cargo test -p nola-engine --lib", "cargo test"),
        ("cargo nextest run -E 'test(foo)'", "cargo nextest run"),
        ("npm run build -- --mode production", "npm run build"),
        ("pnpm run lint", "pnpm run lint"),
        ("git commit -m \"feat: add tier\"", "git commit"),
        ("pytest -q tests/test_api.py", "pytest"),
        ("./gradlew assembleDebug", "./gradlew assembleDebug"),
    ] {
        assert_eq!(suggest_command_prefix(cmd).as_deref(), Some(expected));
    }

    for rejected in [
        "", "cargo test && rm -rf /", "cargo test || echo fail", "cargo test; id", "cargo test | tee out.log",
        "cargo test > out.log", "cargo test < in.txt", "cargo test $(whoami)", "cargo test `whoami`",
        "cargo test\nid", "cat .env", "rm -rf target", "git push --force origin main", "git reset --hard",
        "git clean -fd", "docker rm container1", "kubectl delete pod foo", "terraform destroy",
        "brew uninstall foo", "sudo cargo test", "bash -c 'cargo test'", "sh -c 'pytest'",
        "python3 -c 'import os'", "node -e 'process.exit(0)'", "env FOO=1 cargo test",
        "FOO=1 cargo test", "xargs cargo test", "curl https://example.com",
    ] {
        assert_eq!(suggest_command_prefix(rejected), None, "suggest_command_prefix must reject '{rejected}'");
    }

    let meta = crate::classify_approval_metadata("bash", &json!({"command": "cargo test --lib"}), "cautious");
    assert_eq!(meta.suggested_prefix.as_deref(), Some("cargo test"));
    assert!(meta.allow_session_grant);

    let hub = InteractionHub::new();
    let exp = nola_types::now_ms() + 60_000;
    let rx1 = hub.register_approval("req_1".into(), "conv_1".into(), "bash".into(), "command:cargo test --lib".into(), "cautious".into(), json!({"command": "cargo test --lib"}), exp);
    let rx2 = hub.register_approval("req_2".into(), "conv_1".into(), "bash".into(), "command:cargo test --lib".into(), "cautious".into(), json!({"command": "cargo test --lib"}), exp);
    let pending = hub.pending_for_conversation("conv_1");
    assert!(matches!(&pending[0], PendingInteractionView::Approval { suggested_prefix: Some(p), .. } if p == "cargo test"));

    assert!(hub.resolve_approval("conv_1", "req_1", ApprovalResolution::AllowAlways));
    assert_eq!(rx1.try_recv().unwrap(), true);
    assert_eq!(rx2.try_recv().unwrap(), true);
    assert!(hub.has_session_grant("conv_1", "bash", "command:cargo test --lib"));

    let _rx_sens = hub.register_approval("req_sens".into(), "conv_1".into(), "write_file".into(), "path:.git/hooks/pre-commit".into(), "modifying protected workspace metadata '.git/hooks' requires approval".into(), json!({"path": ".git/hooks/pre-commit"}), exp);
    assert!(!hub.resolve_approval("conv_1", "req_sens", ApprovalResolution::AllowAlways));
    assert!(hub.resolve_approval("conv_1", "req_sens", ApprovalResolution::AllowOnce));
}

#[test]
fn sandbox_first_failure_escalation_prompts_and_retries_unsandboxed_when_approved() {
    use nola_tools::{SandboxMode, ToolHandler};
    use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSpec};
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct SandboxSimBash {
        calls: Arc<AtomicUsize>,
    }
    impl ToolHandler for SandboxSimBash {
        fn spec(&self) -> ToolSpec {
            make_tool_spec("bash", CapabilityDomain::Process, false)
        }
        fn execute(&self, ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if ctx.sandbox_mode == SandboxMode::Disabled && ctx.permission_profile == PermissionProfile::AllowAll {
                ToolExecutionResult::ok_structured(json!({"exit_code": 0, "stdout": "escalated-ok", "stderr": ""}), "Shell exited with status 0")
            } else {
                let mut res = ToolExecutionResult::ok_structured(
                    json!({"exit_code": 1, "stdout": "", "stderr": "touch: /opt/tool.lock: Read-only file system"}),
                    "Shell exited with status 1: Read-only file system",
                );
                res.is_error = true;
                res
            }
        }
    }

    let ws = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new(ws.path());
    assert_eq!(ctx.permission_profile, PermissionProfile::WorkspaceAuto);
    if !nola_tools::sandbox::os_sandbox_would_apply(ctx.sandbox_mode, ctx.permission_profile) {
        return;
    }

    let calls = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::default();
    reg.register(Arc::new(SandboxSimBash { calls: Arc::clone(&calls) }));
    let prompt_reasons = Arc::new(Mutex::new(Vec::<String>::new()));
    let reasons_cb = Arc::clone(&prompt_reasons);
    let mw_approve = crate::ToolExecutionMiddleware::new(
        EffectivePolicy::default(),
        HookRunner::default(),
        Some(Arc::new(move |_, _, reason| {
            reasons_cb.lock().unwrap().push(reason.to_string());
            true
        })),
    );
    let out = mw_approve.execute(&reg, &ctx, "bash", json!({"command": "touch /opt/tool.lock"}));
    assert!(!out.result.is_error, "expected escalated retry to succeed: {:?}", out.result.payload);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "expected sandboxed try + escalated retry");
    let reasons = prompt_reasons.lock().unwrap();
    assert_eq!(reasons.len(), 1);
    assert!(reasons[0].contains("read-only file system") && reasons[0].contains("Run outside sandbox?"), "unexpected escalation prompt reason: {}", reasons[0]);

    let calls_deny = Arc::new(AtomicUsize::new(0));
    let mut reg_deny = ToolRegistry::default();
    reg_deny.register(Arc::new(SandboxSimBash { calls: Arc::clone(&calls_deny) }));
    let mw_deny = crate::ToolExecutionMiddleware::new(EffectivePolicy::default(), HookRunner::default(), Some(Arc::new(|_, _, _| false)));
    assert!(mw_deny.execute(&reg_deny, &ctx, "bash", json!({"command": "touch /opt/tool.lock"})).result.is_error);
    assert_eq!(calls_deny.load(Ordering::SeqCst), 1);
}

#[test]
fn prompt_cache_key_is_session_scoped_and_vision_media_avoids_thrashing() {
    use nola_types::MediaAttachment;

    // 1. Session-scoped prompt_cache_key isolates distinct sessions while staying sticky within a session
    let env = TestEnv::new();
    let seen_keys = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let keys_cb = Arc::clone(&seen_keys);
    let caller = fn_caller(move |route, _req, _stream, _on_delta| {
        keys_cb.lock().unwrap().push(route.prompt_cache_key.clone());
        Ok(text_response("r1", "ok"))
    });
    let engine = env.engine(caller);
    for sid in ["sess_parent_1", "sess_parent_1", "sub_task_child_2"] {
        let mut cfg = default_run_config(Some(sid));
        cfg.route.prompt_cache_key = Some("nola-v2-openai".into());
        engine.run(&ToolContext::new(env.path()), "hi", cfg, |_| {}).unwrap();
    }
    let keys = seen_keys.lock().unwrap();
    assert_eq!(keys.len(), 3);
    let k0 = keys[0].as_deref().expect("expected cache key");
    let k1 = keys[1].as_deref().expect("expected cache key");
    let k2 = keys[2].as_deref().expect("expected cache key");
    assert_eq!(k0, k1, "same session must keep identical prompt_cache_key");
    assert_ne!(k0, k2, "distinct sessions/subagents must not collide on prompt_cache_key");
    assert!(k0.starts_with("nola-v2-openai:") && k0.len() <= 64);
    drop(keys);

    // 1b. Even when route.prompt_cache_key starts as None, loop_runner derives a stable session-scoped key
    seen_keys.lock().unwrap().clear();
    for sid in ["sess_none_a", "sess_none_a", "sess_none_b"] {
        let mut cfg = default_run_config(Some(sid));
        cfg.route.prompt_cache_key = None;
        engine.run(&ToolContext::new(env.path()), "hi", cfg, |_| {}).unwrap();
    }
    {
        let keys = seen_keys.lock().unwrap();
        assert_eq!(keys.len(), 3);
        let a0 = keys[0].as_deref().expect("must derive prompt_cache_key when None");
        let a1 = keys[1].as_deref().expect("must derive prompt_cache_key when None");
        let b0 = keys[2].as_deref().expect("must derive prompt_cache_key when None");
        assert_eq!(a0, a1, "same session must derive identical key");
        assert_ne!(a0, b0, "distinct sessions must derive distinct keys");
        assert!(a0.starts_with("nola:"));
    }

    // 1c. tool_output is in Core tier so Turn 0 exposes it without mid-session tools mutation
    let reg = nola_tools::ToolRegistry::with_builtin_tools();
    let mut cat = crate::ToolCatalog::build_initial(&reg, HostCapabilities::default(), ForceToolSet::Auto);
    assert!(
        cat.active_names().iter().any(|n| n == "tool_output"),
        "tool_output must be in ToolTier::Core from Turn 0"
    );
    assert!(
        cat.activate_tail(&["tool_output".to_string()], &reg).is_empty(),
        "activating tool_output after spill must be a no-op (zero KV prefix mutation)"
    );

    // 2. LoopGuard allows cross-referencing distinct image views without false investigation_stall termination,
    //    while exact identical image repeats still trip the circuit breaker.
    let mut guard = LoopGuard::default();
    let mut img_ok = nola_types::ToolExecutionResult::ok_text("Loaded image");
    img_ok.media.push(MediaAttachment {
        mime_type: "image/png".into(),
        filename: "crop.png".into(),
        bytes_base64: "iVBORw0KGgo=".into(),
        sha256: "deadbeef".into(),
        raw_bytes_len: 8,
    });
    for name in [
        "section.png", "top.png", "side.png", "detail.png",
        "section.png", "top.png", "detail.png", "section.png", "side.png", "top.png",
    ] {
        let batch = vec![("read_file".into(), json!({"path": name}), img_ok.clone())];
        let v = guard.observe_batch_verdict(&batch);
        assert_eq!(v, crate::LoopGuardVerdict::Continue, "distinct image cross-ref on {name} must not trip loop guard");
    }
    for _ in 0..6 {
        let batch = vec![("read_file".into(), json!({"path": "stuck.png"}), img_ok.clone())];
        let v = guard.observe_batch_verdict(&batch);
        if matches!(v, crate::LoopGuardVerdict::TerminateNoProgress(_)) {
            break;
        }
    }

    // 3. Waiting on actively Running background subagents must never trigger loop_guard/no_progress,
    //    while repeating wait on already-completed tasks still trips the circuit breaker.
    let mut sub_guard = LoopGuard::default();
    let running_res = nola_types::ToolExecutionResult::ok_structured(
        json!({"wait_mode": "all", "completed_count": 0, "total": 1, "tasks": [{"task_id": "t1", "status": "running"}]}),
        "Waited (All) for 1 task(s): 0 finished",
    );
    for _ in 0..8 {
        let batch = vec![("task_control".into(), json!({"action": "wait", "task_ids": ["t1"], "wait_ms": 30000}), running_res.clone())];
        assert_eq!(sub_guard.observe_batch_verdict(&batch), crate::LoopGuardVerdict::Continue);
    }
    let done_res = nola_types::ToolExecutionResult::ok_structured(
        json!({"wait_mode": "all", "completed_count": 1, "total": 1, "tasks": [{"task_id": "t1", "status": "completed"}]}),
        "Waited (All) for 1 task(s): 1 finished",
    );
    let mut tripped = false;
    for _ in 0..6 {
        let batch = vec![("task_control".into(), json!({"action": "wait", "task_ids": ["t1"], "wait_ms": 30000}), done_res.clone())];
        if matches!(sub_guard.observe_batch_verdict(&batch), crate::LoopGuardVerdict::TerminateNoProgress(_)) {
            tripped = true;
            break;
        }
    }
    assert!(tripped, "repeating wait on already-completed subagents must still trip circuit breaker");
}
