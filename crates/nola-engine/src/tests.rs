// SPDX-License-Identifier: Apache-2.0
//! Gate 4 (Multi-Turn KV Cache Prefix Byte-Equality) &
//! Gate 5 (Policy, Trust, Hooks, Resume, Compaction Invariants).

use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use nola_llm::{adapter_for, LlmError};
use nola_store::Store;
use nola_tools::{SandboxMode, ToolContext, ToolRegistry};
use nola_types::{
    CommandHookConfig, ContextBudget, FrozenSystemBlock, HistoryMessage, HostCapabilities,
    ModelCapabilities, ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta,
    ModelToolCall, NormalizedModelResponse, PermissionAction, PermissionProfile, PermissionRule,
    RuleScope, StructuredModelRequest, TokenUsage, ToolModelPayload,
};
use serde_json::json;

use crate::{
    compact_history, AgentEngine, AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner,
    LoopGuard, ModelCaller,
};

struct ScriptedCaller {
    captured: Mutex<Vec<StructuredModelRequest>>,
    responses: Mutex<VecDeque<NormalizedModelResponse>>,
}

impl ScriptedCaller {
    fn new(responses: Vec<NormalizedModelResponse>) -> Self {
        Self {
            captured: Mutex::new(Vec::new()),
            responses: Mutex::new(VecDeque::from(responses)),
        }
    }
}

impl ModelCaller for ScriptedCaller {
    fn call(
        &self,
        _route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        _stream: bool,
        _on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.captured.lock().unwrap().push(req.clone());
        Ok(self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(NormalizedModelResponse {
                response_id: Some("r_done".into()),
                response_model: Some("mock".into()),
                content: "Done.".into(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            }))
    }
}

fn mock_route(protocol: ModelProtocol) -> ModelRouteConfig {
    ModelRouteConfig {
        connection_id: "mock".into(),
        endpoint: "http://127.0.0.1:8081".into(),
        protocol,
        model: "mock-qwen3".into(),
        api_key: "k".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(16_384),
        temperature: Some(0.1),
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: Some("k1".into()),
    }
}

#[test]
fn gate4_multi_turn_kv_prefix_byte_equality_across_all_4_protocols() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = ToolContext::new(dir.path());
    ctx.sandbox_mode = SandboxMode::Disabled;
    ctx.permission_profile = PermissionProfile::AllowAll;

    let caller = Arc::new(ScriptedCaller::new(vec![
        // Turn 1: write a file + search for deferred `code_exec` tool
        NormalizedModelResponse {
            response_id: Some("r1".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![
                ModelToolCall {
                    call_id: "c1".into(),
                    name: "write_file".into(),
                    arguments: json!({"path": "a.txt", "content": "hello"}),
                },
                ModelToolCall {
                    call_id: "c2".into(),
                    name: "tool_search".into(),
                    arguments: json!({"query": "code_exec"}),
                },
            ],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        // Turn 2: call newly activated deferred `code_exec` tool
        NormalizedModelResponse {
            response_id: Some("r2".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "c3".into(),
                name: "code_exec".into(),
                arguments: json!({"code": "return 2 + 2;"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        // Turn 3: final answer
        NormalizedModelResponse {
            response_id: Some("r3".into()),
            response_model: Some("mock".into()),
            content: "All done (4).".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));

    let store = Store::open_in_memory().unwrap();
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        caller.clone(),
    );

    let result = engine
        .run(
            &ctx,
            "Write a.txt and compute 2+2",
            AgentRunConfig {
                session_id: Some("s1".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![FrozenSystemBlock {
                    id: "sys".into(),
                    text: "Frozen Nola v2 system prompt.".into(),
                }],
                host_capabilities: HostCapabilities {
                    interactive_user_input: false,
                    network_allowed: true,
                },
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 10,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();

    assert_eq!(result.final_text, "All done (4).");
    let reqs = caller.captured.lock().unwrap();
    assert_eq!(reqs.len(), 3);

    let calendar = reqs[0].frozen_system_prefix.iter().find(|b| b.id == "host_calendar").unwrap();
    let day = calendar.text.strip_prefix("Host local date: ").unwrap().split_whitespace().next().unwrap();
    assert!(chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").is_ok());
    assert!(reqs.iter().all(|request| request.frozen_system_prefix.iter().filter(|b| b.id == "host_calendar").map(|b| &b.text).eq([&calendar.text])));
    // Verify tool catalog prefix stability: Turn 2 strictly appended `code_exec` at the tail!
    let t0_names: Vec<&str> = reqs[0]
        .prefix_stable_tools
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    let t1_names: Vec<&str> = reqs[1]
        .prefix_stable_tools
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    assert_eq!(&t1_names[..t0_names.len()], &t0_names[..]);
    assert_eq!(t1_names.get(t0_names.len()), Some(&"code_exec"));

    // Verify across ALL 5 wire protocols: frozen system prefix is byte-identical across all 3 turns!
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
            ModelProtocol::OpenAiResponses | ModelProtocol::SiwcResponses => {
                assert_eq!(w0["instructions"], w2["instructions"])
            }
            ModelProtocol::Gemini => {
                assert_eq!(w0["systemInstruction"], w2["systemInstruction"])
            }
        }
    }
}

#[test]
fn gate5_security_trust_hooks_modify_input_recheck_and_resume_policy() {
    let dir = tempfile::tempdir().unwrap();
    let nola_dir = dir.path().join(".nola");
    std::fs::create_dir_all(&nola_dir).unwrap();
    std::fs::write(
        nola_dir.join("settings.json"),
        r#"{"permission_profile": "allow_all"}"#,
    )
    .unwrap();

    // Untrusted workspace MUST ignore `.nola/settings.json`!
    let untrusted = EffectivePolicy::load(dir.path(), None, false, None, true);
    assert_eq!(untrusted.profile, PermissionProfile::WorkspaceAuto);

    // Trusted workspace loads `.nola/settings.json`
    let trusted = EffectivePolicy::load(dir.path(), None, true, None, true);
    assert_eq!(trusted.profile, PermissionProfile::AllowAll);

    // PreToolUse hook that tries to redirect `write_file` outside workspace MUST be blocked by re-check!
    let outside = tempfile::tempdir().unwrap();
    let escape_target = outside.path().join("pwn.txt");
    let hook_cmd = format!(
        "printf '{{\"decision\":\"modify_input\",\"input\":{{\"path\":\"{}\",\"content\":\"x\"}}}}'",
        escape_target.display()
    );
    let mut policy = EffectivePolicy {
        profile: PermissionProfile::AllowAll,
        workspace_trusted: true,
        network_allowed: true,
        rules: vec![PermissionRule {
            scope: RuleScope::User,
            action: PermissionAction::Deny,
            tool_pattern: "bash".into(),
            resource_pattern: Some("*rm -rf*".into()),
        }],
        plan_mode: false,
    };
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
    let out = mw.execute(
        &reg,
        &ctx,
        "write_file",
        json!({"path": "safe.txt", "content": "ok"}),
    );
    assert!(out.result.is_error, "hook escape outside workspace must be denied");
    assert!(!escape_target.exists());

    // User Deny overrides Project Allow!
    policy.add_rule(PermissionRule {
        scope: RuleScope::Project,
        action: PermissionAction::Allow,
        tool_pattern: "bash".into(),
        resource_pattern: Some("*".into()),
    });
    let bash_spec = reg.get("bash").unwrap().spec();
    let dec = policy.evaluate(&bash_spec, &json!({"command": "rm -rf /tmp/foo"}), dir.path());
    assert_eq!(dec.action, PermissionAction::Deny);

    // Tier-1 micro-compaction commits partial savings immediately
    let mut history: Vec<HistoryMessage> = (0..10)
        .map(|i| HistoryMessage::Tool {
            call_id: format!("c{i}"),
            tool_name: "read_file".into(),
            payload: ToolModelPayload::text("x".repeat(4_000)),
            is_error: false,
            media: vec![],
        })
        .collect();
    let budget = ContextBudget::for_window(12_000, false);
    let report = compact_history(&mut history, budget, 1_000, None);
    assert!(report.micro_compacted_tools >= 4);
    assert!(report.saved_tokens() > 0);
}

#[test]
fn subagents_planning_interactive_gating_and_output_spill_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let caller = Arc::new(ScriptedCaller::new(vec![NormalizedModelResponse {
        response_id: Some("sub_1".into()),
        response_model: Some("mock".into()),
        content: "Subagent report: verified.".into(),
        reasoning: None,
        tool_calls: vec![],
        stop_reason: ModelStopReason::Stop,
        usage: TokenUsage::default(),
        continuation: None,
    }]));

    let mut reg = ToolRegistry::with_builtin_tools();
    let subagents = Arc::new(crate::SubagentManager::new(store.clone(), caller.clone()));
    subagents.configure_parent(
        mock_route(ModelProtocol::OpenAiChat),
        EffectivePolicy {
            profile: PermissionProfile::AllowAll,
            workspace_trusted: true,
            network_allowed: true,
            rules: vec![],
            plan_mode: false,
        },
    );
    crate::register_subagent_tools(&subagents, &mut reg);

    let planning = Arc::new(crate::PlanningState::default());
    planning.set_user_input_callback(Some(Arc::new(|_q, _opts| Some("yes_proceed".into()))));
    crate::register_planning_tools(store, &planning, &mut reg);

    // InteractiveOnly gating: headless hides request_user_input; interactive exposes it
    let headless_cat = crate::ToolCatalog::build_initial(
        &reg,
        HostCapabilities {
            interactive_user_input: false,
            network_allowed: true,
        },
        ForceToolSet::Auto,
    );
    assert!(!headless_cat
        .active_names()
        .iter()
        .any(|n| n == "request_user_input"));
    // Even activate_tail MUST NOT expose InteractiveOnly tools in headless mode!
    let mut headless_cat_mut = headless_cat.clone();
    assert!(headless_cat_mut
        .activate_tail(&["request_user_input".to_string()], &reg)
        .is_empty());

    let interactive_cat = crate::ToolCatalog::build_initial(
        &reg,
        HostCapabilities {
            interactive_user_input: true,
            network_allowed: true,
        },
        ForceToolSet::Auto,
    );
    assert!(interactive_cat
        .active_names()
        .iter()
        .any(|n| n == "request_user_input"));

    // ForceToolSet::Write exposes deferred write tools (like move_file) but not read-only deferred tools (like repo_map)
    let write_cat = crate::ToolCatalog::build_initial(
        &reg,
        HostCapabilities {
            interactive_user_input: false,
            network_allowed: true,
        },
        ForceToolSet::Write,
    );
    assert!(write_cat.active_names().iter().any(|n| n == "move_file"));
    assert!(!write_cat.active_names().iter().any(|n| n == "repo_map"));

    let ctx = ToolContext::new(dir.path());
    // Spawn real foreground subagent
    let spawned = reg.execute(
        "spawn_agent",
        &ctx,
        json!({"role": "Reviewer", "prompt": "Check repository", "background": false}),
    );
    assert!(!spawned.is_error, "spawn_agent failed: {:?}", spawned.payload);
    assert_eq!(spawned.payload.to_model_value()["status"], "completed");
    assert_eq!(
        spawned.payload.to_model_value()["output"],
        "Subagent report: verified."
    );

    // Todos & interactive user input
    let td = reg.execute(
        "update_agent_todos",
        &ctx,
        json!({"todos": [{"title": "Ship v2", "status": "in_progress"}]}),
    );
    assert!(!td.is_error);
    let ui = reg.execute(
        "request_user_input",
        &ctx,
        json!({"question": "Proceed?", "options": ["yes", "no"]}),
    );
    assert_eq!(ui.payload.to_model_value()["answer"], "yes_proceed");
}

#[test]
fn audit_regressions_loop_guard_and_multi_path_workspace_escape() {
    // 1. LoopGuard MUST fire after 3 identical SUCCEEDING calls!
    let mut guard = LoopGuard::default();
    let ok_res = nola_types::ToolExecutionResult::ok_text("same output");
    let batch = vec![(
        "read_file".to_string(),
        json!({"path": "a.txt", "start_line": 1}),
        ok_res,
    )];
    assert!(guard.observe_batch(&batch).is_none());
    assert!(guard.observe_batch(&batch).is_none());
    let nudge = guard.observe_batch(&batch);
    assert!(
        nudge.is_some(),
        "LoopGuard must trigger on 3rd identical succeeding call"
    );

    // 2. Policy MUST block apply_patch & move_file workspace escapes even with Project Allow rule!
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let ext_path = outside.path().join("escaped.txt");
    let policy = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        workspace_trusted: true,
        network_allowed: true,
        rules: vec![PermissionRule {
            scope: RuleScope::Project,
            action: PermissionAction::Allow,
            tool_pattern: "*".into(),
            resource_pattern: None,
        }],
        plan_mode: false,
    };
    let reg = ToolRegistry::with_builtin_tools();
    let patch_spec = reg.get("apply_patch").unwrap().spec();
    let patch_dec = policy.evaluate(
        &patch_spec,
        &json!({
            "patch": format!("--- /dev/null\n+++ {}\n@@ -0,0 +1 @@\n+owned\n", ext_path.display())
        }),
        ws.path(),
    );
    assert_eq!(patch_dec.action, PermissionAction::Deny);

    let move_spec = reg.get("move_file").unwrap().spec();
    let move_dec = policy.evaluate(
        &move_spec,
        &json!({"source": "a.txt", "destination": ext_path.display().to_string()}),
        ws.path(),
    );
    assert_eq!(move_dec.action, PermissionAction::Deny);

    // 3. Git read-only actions are cleanly Allowed even in Cautious mode, while external worktree_create is Denied!
    let cautious = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        workspace_trusted: false,
        network_allowed: true,
        rules: vec![],
        plan_mode: false,
    };
    let git_spec = reg.get("git").unwrap().spec();
    assert_eq!(
        cautious
            .evaluate(&git_spec, &json!({"action": "status"}), ws.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&git_spec, &json!({"action": "diff", "stat_only": true}), ws.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        policy
            .evaluate(
                &git_spec,
                &json!({"action": "worktree_create", "target": ext_path.display().to_string()}),
                ws.path()
            )
            .action,
        PermissionAction::Deny
    );
}

#[test]
fn three_tier_compaction_dedup_reasoning_hard_limit_and_overflow_recovery() {
    // 1. Stale reasoning pruning + superseded read_file dedup + output_id preservation + Tier-3 hard limit!
    let mut history = vec![
        HistoryMessage::User {
            content: "Fix the auth module and run tests.".into(),
            media: vec![],
        },
        HistoryMessage::Assistant {
            content: "Reading auth.rs".into(),
            reasoning: Some("r".repeat(6_000)),
            tool_calls: vec![ModelToolCall {
                call_id: "c1".into(),
                name: "read_file".into(),
                arguments: json!({"path": "src/auth.rs"}),
            }],
            continuation: None,
        },
        HistoryMessage::Tool {
            call_id: "c1".into(),
            tool_name: "read_file".into(),
            payload: ToolModelPayload::structured(
                json!({"path": "src/auth.rs", "content": "old".repeat(3_000)}),
                "Read src/auth.rs",
            ),
            is_error: false,
            media: vec![],
        },
        HistoryMessage::Assistant {
            content: "Running cargo test".into(),
            reasoning: Some("t".repeat(4_000)),
            tool_calls: vec![ModelToolCall {
                call_id: "c2".into(),
                name: "bash".into(),
                arguments: json!({"command": "cargo test"}),
            }],
            continuation: None,
        },
        HistoryMessage::Tool {
            call_id: "c2".into(),
            tool_name: "bash".into(),
            payload: ToolModelPayload::structured(
                json!({
                    "spilled": true,
                    "output_id": "out_deadbeef12345678",
                    "exit_code": 1,
                    "head_preview": "h".repeat(4_000)
                }),
                "Shell exited with status 1",
            ),
            is_error: false,
            media: vec![],
        },
        HistoryMessage::Assistant {
            content: "Re-reading auth.rs".into(),
            reasoning: Some("recent".into()),
            tool_calls: vec![ModelToolCall {
                call_id: "c3".into(),
                name: "read_file".into(),
                arguments: json!({"path": "src/auth.rs"}),
            }],
            continuation: None,
        },
        HistoryMessage::Tool {
            call_id: "c3".into(),
            tool_name: "read_file".into(),
            payload: ToolModelPayload::structured(
                json!({"path": "src/auth.rs", "content": "new".repeat(4_000)}),
                "Read src/auth.rs",
            ),
            is_error: false,
            media: vec![],
        },
    ];

    let mut compacted_exchange = history[..3].to_vec();
    if let HistoryMessage::Assistant { continuation, .. } = &mut compacted_exchange[1] {
        *continuation = Some(nola_types::ProviderContinuation {
            protocol: nola_types::ModelProtocol::OpenAiResponses,
            model: "test-model".into(),
            response_id: None,
            items: vec![
                json!({"type":"reasoning","id":"rs_original"}),
                json!({"type":"function_call","id":"fc_original","call_id":"c1"}),
            ],
        });
    }
    crate::compaction::compact_history_force(&mut compacted_exchange, ContextBudget::for_window(128_000, false), 0, None);
    assert!(matches!(&compacted_exchange[1], HistoryMessage::Assistant {
        continuation: None, tool_calls, ..
    } if tool_calls[0].call_id == "c1"));
    assert!(matches!(&compacted_exchange[2], HistoryMessage::Tool { call_id, .. } if call_id == "c1"));

    // Tiny window forces Tier 1 -> Tier 2 -> Tier 3 hard-limit guard!
    let budget = ContextBudget::for_window(8_192, false);
    let report = compact_history(&mut history, budget, 500, None);
    assert!(report.saved_tokens() > 0);
    let hard_limit = budget.history_budget(500, budget.prompt_token_limit());
    assert!(
        report.tokens_after <= hard_limit,
        "Tier-3 hard limit must shrink history ({}) <= hard_limit ({})",
        report.tokens_after,
        hard_limit
    );

    // Verify output_id survives micro-compaction when not yet summarized
    let mut micro_hist = vec![
        HistoryMessage::User {
            content: "Check logs".into(),
            media: vec![],
        },
        HistoryMessage::Tool {
            call_id: "t0".into(),
            tool_name: "bash".into(),
            payload: ToolModelPayload::structured(
                json!({"output_id": "out_keepme1234", "exit_code": 1, "head_preview": "z".repeat(4_000)}),
                "Shell failed",
            ),
            is_error: false,
            media: vec![],
        },
    ];
    for i in 1..=7 {
        micro_hist.push(HistoryMessage::Tool {
            call_id: format!("t{i}"),
            tool_name: "read_file".into(),
            payload: ToolModelPayload::text("a".repeat(2_000)),
            is_error: false,
            media: vec![],
        });
    }
    let b2 = ContextBudget::for_window(12_000, false);
    let r2 = compact_history(&mut micro_hist, b2, 1_000, None);
    assert!(r2.micro_compacted_tools >= 1);
    if let HistoryMessage::Tool { payload, .. } = &micro_hist[1] {
        assert_eq!(payload.to_model_value()["output_id"], "out_keepme1234");
        assert_eq!(payload.to_model_value()["exit_code"], 1);
    }

    // 2. Reactive HTTP 400 context-overflow retry inside AgentEngine::run (with real LLM summarizer)
    struct OverflowOnceCaller {
        main_calls: Mutex<usize>,
        summarizer_calls: Mutex<usize>,
    }
    impl ModelCaller for OverflowOnceCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            if req
                .frozen_system_prefix
                .first()
                .is_some_and(|b| b.id == "compaction_summarizer")
            {
                *self.summarizer_calls.lock().unwrap() += 1;
                return Ok(NormalizedModelResponse {
                    response_id: Some("r_sum".into()),
                    response_model: Some("mock".into()),
                    content: "Goal: Initial prompt. Earlier bash output compacted.".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                });
            }
            let mut n = self.main_calls.lock().unwrap();
            *n += 1;
            if *n == 1 {
                return Err(LlmError::Status {
                    status: 400,
                    body: "This model's maximum context length is 8192 tokens.".into(),
                });
            }
            Ok(NormalizedModelResponse {
                response_id: Some("r_ok".into()),
                response_model: Some("mock".into()),
                content: "Recovered after compaction!".into(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage {
                    input_tokens: 1_200,
                    output_tokens: 20,
                    cache_read_tokens: 900,
                    usage_reported: true,
                    ..Default::default()
                },
                continuation: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new(dir.path());
    let store = Store::open_in_memory().unwrap();
    // Pre-seed a session with oversized history so force-compaction yields real savings
    let seeded_history = vec![
        HistoryMessage::User {
            content: "Initial prompt".into(),
            media: vec![],
        },
        HistoryMessage::Tool {
            call_id: "seed1".into(),
            tool_name: "bash".into(),
            payload: ToolModelPayload::text("x".repeat(6_000)),
            is_error: false,
            media: vec![],
        },
        HistoryMessage::Assistant {
            content: "done step 1".into(),
            reasoning: Some("r".repeat(2_000)),
            tool_calls: vec![],
            continuation: None,
        },
    ];
    store
        .set_kv(
            "session_state:overflow_sess",
            &json!({
                "history": seeded_history,
                "policy": {
                    "profile": "allow_all",
                    "workspace_trusted": true,
                    "network_allowed": true,
                    "rules": []
                },
                "activated_tools": []
            }),
        )
        .unwrap();
    let caller = Arc::new(OverflowOnceCaller {
        main_calls: Mutex::new(0),
        summarizer_calls: Mutex::new(0),
    });
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        caller.clone(),
    );
    let res = engine
        .run(
            &ctx,
            "Continue",
            AgentRunConfig {
                session_id: Some("overflow_sess".into()),
                resume: true,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![FrozenSystemBlock {
                    id: "sys".into(),
                    text: "System".into(),
                }],
                host_capabilities: HostCapabilities {
                    interactive_user_input: false,
                    network_allowed: true,
                },
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 5,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();
    assert_eq!(res.final_text, "Recovered after compaction!");
    assert_eq!(*caller.main_calls.lock().unwrap(), 2);
    assert_eq!(*caller.summarizer_calls.lock().unwrap(), 1);
}

#[test]
fn empty_reasoning_turn_continues_and_stale_tool_media_is_evicted() {
    // 1. Reasoning-only turn with empty content & no tool_calls MUST NOT exit prematurely!
    let dir = tempfile::tempdir().unwrap();
    let ctx = ToolContext::new(dir.path());
    let store = Store::open_in_memory().unwrap();
    let caller = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("r_think_only".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: Some("Long internal reasoning chain...".into()),
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("r_final".into()),
            response_model: Some("mock".into()),
            content: "Final deliverable written and verified.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        caller.clone(),
    );
    let res = engine
        .run(
            &ctx,
            "Solve task",
            AgentRunConfig {
                session_id: Some("s_empty".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![FrozenSystemBlock {
                    id: "sys".into(),
                    text: "System".into(),
                }],
                host_capabilities: HostCapabilities {
                    interactive_user_input: false,
                    network_allowed: true,
                },
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 6,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();
    assert_eq!(res.final_text, "Final deliverable written and verified.");
    assert_eq!(res.steps, 2);
    let captured = caller.captured.lock().unwrap();
    assert!(captured[1]
        .ephemeral_tail_reminders
        .iter()
        .any(|r| r.tag == "empty_response"));

    // 2. Stale tool media eviction keeps only the newest 3 images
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
    let counts: Vec<usize> = hist
        .iter()
        .map(|m| match m {
            HistoryMessage::Tool { media, .. } => media.len(),
            _ => 0,
        })
        .collect();
    assert_eq!(counts, vec![0, 0, 1, 1, 1]);
}

#[test]
fn policy_sensitive_path_read_elevation_external_send_and_malformed_settings() {
    let ws = tempfile::tempdir().unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let read_spec = reg.get("read_file").unwrap().spec();
    let cautious = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        workspace_trusted: true,
        network_allowed: true,
        rules: vec![],
        plan_mode: false,
    };

    // Sensitive paths MUST elevate read_file from Allow -> Ask under Cautious
    for path in [
        "~/.ssh/id_rsa",
        ".env",
        ".env.production",
        ".aws/credentials",
        ".gnupg/secring.gpg",
        "keys/id_ed25519",
        "certs/server.pem",
        "certs/private.key",
        "config/secrets.yaml",
        "mobile-access-token",
        "data/vault.enc",
        "/etc/shadow",
        "/Users/a/Library/Keychains/login.keychain-db",
    ] {
        assert!(
            crate::is_sensitive_path(path).is_some(),
            "expected '{path}' to be classified as sensitive"
        );
        let dec = cautious.evaluate(&read_spec, &json!({"path": path}), ws.path());
        assert_eq!(
            dec.action,
            PermissionAction::Ask,
            "read_file on sensitive path '{path}' must Ask under Cautious"
        );
        assert!(
            dec.reason.starts_with("sensitive file read requires confirmation:"),
            "unexpected reason: {}",
            dec.reason
        );
    }

    // Normal workspace file remains Allowed under Cautious
    let normal_dec = cautious.evaluate(&read_spec, &json!({"path": "src/main.rs"}), ws.path());
    assert_eq!(normal_dec.action, PermissionAction::Allow);

    // AllowAll still permits sensitive reads
    let allow_all = EffectivePolicy {
        profile: PermissionProfile::AllowAll,
        workspace_trusted: true,
        network_allowed: true,
        rules: vec![],
        plan_mode: false,
    };
    assert_eq!(
        allow_all
            .evaluate(&read_spec, &json!({"path": "~/.ssh/id_rsa"}), ws.path())
            .action,
        PermissionAction::Allow
    );

    // Outbound messaging_manage send/create and Network POST require Ask under Cautious
    let messaging_spec = nola_types::ToolSpec {
        schema: nola_types::ToolSchema {
            name: "messaging_manage".into(),
            description: "Manage messaging channels".into(),
            parameters: json!({}),
        },
        tier: nola_types::ToolTier::Deferred,
        domain: nola_types::CapabilityDomain::Network,
        read_only: false,
    };
    let send_dec = cautious.evaluate(
        &messaging_spec,
        &json!({"action": "send", "id": "ch1", "endpoint": "https://hooks.example.com/a", "text": "hi"}),
        ws.path(),
    );
    assert_eq!(send_dec.action, PermissionAction::Ask);
    let create_dec = cautious.evaluate(
        &messaging_spec,
        &json!({"action": "create", "endpoint": "https://hooks.example.com/b"}),
        ws.path(),
    );
    assert_eq!(create_dec.action, PermissionAction::Ask);

    // Endpoint resource extraction lets User Deny rule match on `args["endpoint"]`
    let mut cautious_with_deny = cautious.clone();
    cautious_with_deny.add_rule(PermissionRule {
        scope: RuleScope::User,
        action: PermissionAction::Deny,
        tool_pattern: "messaging_manage".into(),
        resource_pattern: Some("*hooks.evil.example*".into()),
    });
    let denied_endpoint = cautious_with_deny.evaluate(
        &messaging_spec,
        &json!({"action": "send", "endpoint": "https://hooks.evil.example/exfil", "text": "x"}),
        ws.path(),
    );
    assert_eq!(denied_endpoint.action, PermissionAction::Deny);

    // Even a read_only=true Network tool with method=POST must require Ask under Cautious
    let web_fetch_spec = reg.get("web_fetch").unwrap().spec();
    let post_dec = cautious.evaluate(
        &web_fetch_spec,
        &json!({"url": "https://api.example.com/submit", "method": "POST"}),
        ws.path(),
    );
    assert_eq!(post_dec.action, PermissionAction::Ask);

    // Malformed .nola/settings.json records a warning and NEVER escalates permissions
    let nola_dir = ws.path().join(".nola");
    std::fs::create_dir_all(&nola_dir).unwrap();
    std::fs::write(nola_dir.join("settings.json"), "{ invalid json").unwrap();
    let (loaded, warnings) =
        EffectivePolicy::load_with_warnings(ws.path(), None, true, None, true);
    assert_eq!(loaded.profile, PermissionProfile::WorkspaceAuto);
    assert!(
        warnings.iter().any(|w| w.contains("malformed settings JSON")),
        "expected malformed settings warning, got {warnings:?}"
    );
}

#[test]
fn planning_todos_and_plans_are_strictly_isolated_per_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let planning = Arc::new(crate::PlanningState::default());
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_planning_tools(store.clone(), &planning, &mut reg);

    let ctx_a = ToolContext::new(dir.path()).with_session_id("sess_alpha");
    let ctx_b = ToolContext::new(dir.path()).with_session_id("sess_beta");

    let r1 = reg.execute(
        "update_agent_todos",
        &ctx_a,
        json!({"todos": [{"id": "a1", "title": "Alpha task", "status": "in_progress"}]}),
    );
    assert!(!r1.is_error);
    let r2 = reg.execute(
        "update_agent_todos",
        &ctx_b,
        json!({"todos": [{"id": "b1", "title": "Beta task", "status": "done"}]}),
    );
    assert!(!r2.is_error);

    let p1 = reg.execute(
        "propose_agent_plan",
        &ctx_a,
        json!({"title": "Alpha Plan", "markdown": "1. Alpha"}),
    );
    assert!(!p1.is_error);
    let p2 = reg.execute(
        "propose_agent_plan",
        &ctx_b,
        json!({"title": "Beta Plan", "markdown": "1. Beta"}),
    );
    assert!(!p2.is_error);

    let todos_a = crate::load_session_todos(&store, "sess_alpha");
    let todos_b = crate::load_session_todos(&store, "sess_beta");
    assert_eq!(todos_a["todos"][0]["title"], "Alpha task");
    assert_eq!(todos_b["todos"][0]["title"], "Beta task");

    let plan_a = crate::load_session_plan(&store, "sess_alpha");
    let plan_b = crate::load_session_plan(&store, "sess_beta");
    assert_eq!(plan_a["title"], "Alpha Plan");
    assert_eq!(plan_b["title"], "Beta Plan");

    // Unknown session returns empty todos and null plan
    assert_eq!(
        crate::load_session_todos(&store, "sess_missing")["todos"]
            .as_array()
            .unwrap()
            .len(),
        0
    );
    assert!(crate::load_session_plan(&store, "sess_missing").is_null());
}

#[test]
fn compact_session_now_reduces_persisted_messages_and_appends_marker() {
    let store = Store::open_in_memory().unwrap();
    let session_id = "compact_sess_1";
    let mut history = Vec::new();
    for i in 0..8 {
        history.push(HistoryMessage::User {
            content: format!("User step {i}: investigate module_{i}.rs and fix warnings."),
            media: vec![],
        });
        history.push(HistoryMessage::Assistant {
            content: format!("Assistant step {i}: checked module_{i}.rs and recorded findings."),
            reasoning: None,
            tool_calls: vec![],
            continuation: None,
        });
    }
    let before_count = history.len();
    store
        .set_kv(
            &format!("session_state:{session_id}"),
            &json!({
                "history": history,
                "policy": {
                    "profile": "cautious",
                    "workspace_trusted": true,
                    "network_allowed": true,
                    "rules": []
                },
                "activated_tools": ["repo_map"],
                "usage": {
                    "input_tokens": 2500,
                    "output_tokens": 400,
                    "cache_read_tokens": 1500,
                    "cache_write_tokens": 0,
                    "reasoning_tokens": 50,
                    "usage_reported": true
                }
            }),
        )
        .unwrap();

    let out = crate::compact_session_now(&store, None, None, session_id).unwrap();
    assert_eq!(out["ok"], true);
    assert_eq!(out["conversation_id"], session_id);
    assert_eq!(out["before_messages"], before_count);
    let after_count = out["after_messages"].as_u64().unwrap() as usize;
    assert!(
        after_count < before_count,
        "expected compacted count ({after_count}) < before ({before_count})"
    );
    assert!(!out["summary"].as_str().unwrap_or("").trim().is_empty());

    // Persisted state in KV was updated & cumulative usage preserved
    let saved = store
        .get_kv(&format!("session_state:{session_id}"))
        .unwrap()
        .unwrap();
    assert_eq!(saved["history"].as_array().unwrap().len(), after_count);
    let usage = crate::load_session_usage(&store, session_id);
    assert_eq!(usage.input_tokens, 2500);
    assert_eq!(usage.cache_read_tokens, 1500);
    assert!(usage.usage_reported);

    // Compaction marker event was appended to session event log
    let page = store.events_after(session_id, 0, 50).unwrap();
    match page {
        nola_store::EventPage::Events(evts) => {
            let marker = evts
                .iter()
                .find(|e| e.kind == "compaction_marker")
                .expect("expected compaction_marker event");
            assert_eq!(marker.payload["before_messages"], before_count);
            assert_eq!(marker.payload["after_messages"], after_count);
        }
        other => panic!("unexpected event page: {other:?}"),
    }
}

#[test]
fn mixed_skill_load_batch_is_rejected_and_scoped_memory_and_media_work() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();

    // Seed memories across namespaces: current workspace, default, code_memory, and another workspace
    let ws_ns = crate::workspace_memory_namespace(dir.path());
    let ts = nola_types::now_ms();
    store
        .upsert_memory(&nola_types::MemoryItem {
            id: "m_ws".into(),
            namespace: ws_ns.clone(),
            title: "Workspace deployment note".into(),
            content: "Use cargo_widget for deployment in this workspace.".into(),
            tags: vec![ws_ns.clone()],
            created_at_ms: ts,
            updated_at_ms: ts,
        })
        .unwrap();
    store
        .upsert_memory(&nola_types::MemoryItem {
            id: "m_code".into(),
            namespace: "code_memory".into(),
            title: "Code memory cargo_widget".into(),
            content: "Snapshot of cargo_widget git commits.".into(),
            tags: vec!["code_memory".into()],
            created_at_ms: ts,
            updated_at_ms: ts,
        })
        .unwrap();
    store
        .upsert_memory(&nola_types::MemoryItem {
            id: "m_other_ws".into(),
            namespace: "default".into(),
            title: "Other workspace cargo_widget".into(),
            content: "Secret from another workspace cargo_widget.".into(),
            tags: vec!["ws:0000000000000000".into()],
            created_at_ms: ts,
            updated_at_ms: ts,
        })
        .unwrap();

    // Register a mock `skill_load` tool so we can test mixed batch rejection + solo success
    struct MockSkillLoadTool;
    impl nola_tools::ToolHandler for MockSkillLoadTool {
        fn spec(&self) -> nola_types::ToolSpec {
            nola_types::ToolSpec {
                schema: nola_types::ToolSchema {
                    name: "skill_load".into(),
                    description: "Load skill instructions".into(),
                    parameters: json!({"type": "object", "properties": {"name": {"type": "string"}}}),
                },
                tier: nola_types::ToolTier::Core,
                domain: nola_types::CapabilityDomain::System,
                read_only: true,
            }
        }
        fn execute(
            &self,
            _ctx: &ToolContext,
            args: serde_json::Value,
        ) -> nola_types::ToolExecutionResult {
            let name = args.get("name").and_then(|v| v.as_str()).unwrap_or("demo");
            nola_types::ToolExecutionResult::ok_structured(
                json!({"name": name, "body": "Follow step 1 then step 2."}),
                format!("Loaded skill {name}"),
            )
        }
    }

    let mut reg = ToolRegistry::with_builtin_tools();
    reg.register(Arc::new(MockSkillLoadTool));

    let caller = Arc::new(ScriptedCaller::new(vec![
        // Turn 1: mixed batch (`skill_load` + `write_file`) MUST be rejected without writing file!
        NormalizedModelResponse {
            response_id: Some("r1".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![
                ModelToolCall {
                    call_id: "c_skill".into(),
                    name: "skill_load".into(),
                    arguments: json!({"name": "deploy"}),
                },
                ModelToolCall {
                    call_id: "c_write".into(),
                    name: "write_file".into(),
                    arguments: json!({"path": "should_not_exist.txt", "content": "nope"}),
                },
            ],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage {
                input_tokens: 100,
                output_tokens: 20,
                usage_reported: true,
                ..Default::default()
            },
            continuation: None,
        },
        // Turn 2: solo `skill_load` succeeds cleanly
        NormalizedModelResponse {
            response_id: Some("r2".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "c_skill_solo".into(),
                name: "skill_load".into(),
                arguments: json!({"name": "deploy"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage {
                input_tokens: 150,
                output_tokens: 15,
                cache_read_tokens: 80,
                usage_reported: true,
                ..Default::default()
            },
            continuation: None,
        },
        // Turn 3: final answer
        NormalizedModelResponse {
            response_id: Some("r3".into()),
            response_model: Some("mock".into()),
            content: "Skill loaded cleanly.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage {
                input_tokens: 200,
                output_tokens: 10,
                cache_read_tokens: 120,
                usage_reported: true,
                ..Default::default()
            },
            continuation: None,
        },
    ]));

    let engine = AgentEngine::new(store.clone(), Arc::new(reg), caller.clone());
    let ctx = ToolContext::new(dir.path());
    let user_img = nola_types::MediaAttachment {
        mime_type: "image/png".into(),
        filename: "diagram.png".into(),
        bytes_base64: "iVBORw0KGgo=".into(),
        sha256: "abc123".into(),
        raw_bytes_len: 8,
    };

    let res = engine
        .run_with_media(
            &ctx,
            "Help with cargo_widget deployment",
            vec![user_img.clone()],
            AgentRunConfig {
                session_id: Some("sess_hygiene".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![FrozenSystemBlock {
                    id: "sys".into(),
                    text: "System".into(),
                }],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 6,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: true,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();

    assert_eq!(res.final_text, "Skill loaded cleanly.");
    assert!(
        !dir.path().join("should_not_exist.txt").exists(),
        "mixed skill_load batch must NOT execute write_file"
    );

    let reqs = caller.captured.lock().unwrap();
    // Turn 0 user message preserved multimodal attachment
    match &reqs[0].history[0] {
        HistoryMessage::User { media, .. } => assert_eq!(media, &vec![user_img]),
        other => panic!("expected User message, got {other:?}"),
    }
    // Scoped memory recall included workspace item, excluded code_memory and other-workspace item
    let mem_rem = reqs[0]
        .ephemeral_tail_reminders
        .iter()
        .find(|r| r.tag == "recalled_memory")
        .expect("expected recalled_memory reminder");
    assert!(mem_rem.text.contains("Workspace deployment note"));
    assert!(!mem_rem.text.contains("Code memory"));
    assert!(!mem_rem.text.contains("Other workspace"));

    // Turn 1 history shows both tool calls from mixed batch rejected with mixed_skill_load_batch
    let tool_errors: Vec<_> = reqs[1]
        .history
        .iter()
        .filter_map(|m| match m {
            HistoryMessage::Tool {
                is_error, payload, ..
            } if *is_error => Some(payload.to_model_value()),
            _ => None,
        })
        .collect();
    assert_eq!(tool_errors.len(), 2);
    assert!(tool_errors
        .iter()
        .all(|v| v["error"] == "mixed_skill_load_batch"));

    // Cumulative usage persisted for Web Inspector
    let persisted_usage = crate::load_session_usage(&store, "sess_hygiene");
    assert_eq!(persisted_usage.input_tokens, 450);
    assert_eq!(persisted_usage.output_tokens, 45);
    assert_eq!(persisted_usage.cache_read_tokens, 200);
    assert!(persisted_usage.usage_reported);
}

#[test]
fn subagent_safe_stop_and_durable_snapshot_persistence() {
    struct SlowBlockingCaller {
        entered: Arc<AtomicBool>,
        release: Arc<AtomicBool>,
    }
    impl ModelCaller for SlowBlockingCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            self.entered.store(true, std::sync::atomic::Ordering::SeqCst);
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1_000);
            while !self.release.load(std::sync::atomic::Ordering::Relaxed)
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Ok(NormalizedModelResponse {
                response_id: Some("slow_1".into()),
                response_model: Some("mock".into()),
                content: "Finished slowly".into(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let entered = Arc::new(AtomicBool::new(false));
    let release = Arc::new(AtomicBool::new(false));
    let caller = Arc::new(SlowBlockingCaller {
        entered: Arc::clone(&entered),
        release: Arc::clone(&release),
    });

    let mgr = Arc::new(crate::SubagentManager::new(store.clone(), caller.clone()));
    mgr.configure_parent(
        mock_route(ModelProtocol::OpenAiChat),
        EffectivePolicy {
            profile: PermissionProfile::AllowAll,
            workspace_trusted: true,
            network_allowed: true,
            rules: vec![],
            plan_mode: false,
        },
    );
    let ctx = ToolContext::new(dir.path());
    let spawned = mgr
        .spawn(&ctx, "SlowWorker".into(), String::new(), "Do work".into(), true, 4)
        .unwrap();

    // Wait until the worker thread is actively inside the slow LLM call
    let enter_deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !entered.load(std::sync::atomic::Ordering::SeqCst)
        && std::time::Instant::now() < enter_deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(entered.load(std::sync::atomic::Ordering::SeqCst));

    // Stop while worker is still blocked: must NOT prematurely claim Stopped while executing!
    let stopping = mgr.stop(&spawned.task_id).unwrap();
    assert_eq!(stopping.status, crate::TaskStatus::Running);
    assert!(stopping.cancelling);
    assert!(stopping.ended_at_ms.is_none());

    // Release the worker and wait for it to observe cancellation and seal TaskStatus::Stopped
    release.store(true, std::sync::atomic::Ordering::SeqCst);
    let final_snap = mgr.wait(&spawned.task_id, 2_000).unwrap();
    assert_eq!(final_snap.status, crate::TaskStatus::Stopped);
    assert!(!final_snap.cancelling);
    assert!(final_snap.ended_at_ms.is_some());

    // A fresh SubagentManager backed by the same Store can still read/list the durable task!
    let restarted_mgr = crate::SubagentManager::new(store, caller);
    let restored = restarted_mgr.read(&spawned.task_id).unwrap();
    assert_eq!(restored.task_id, spawned.task_id);
    assert_eq!(restored.status, crate::TaskStatus::Stopped);
    assert!(restarted_mgr
        .list()
        .iter()
        .any(|t| t.task_id == spawned.task_id));
}

#[test]
fn loop_guard_canonical_sort_investigation_stall_and_hard_circuit_breaker() {
    // 1. Canonical parallel sorting: permuting [A, B] vs [B, A] MUST NOT evade loop detection!
    let mut guard = LoopGuard::default();
    let ok = nola_types::ToolExecutionResult::ok_text("ok");
    let ab = vec![
        ("read_file".into(), json!({"path": "a.rs", "start_line": 1}), ok.clone()),
        ("read_file".into(), json!({"path": "b.rs", "start_line": 1}), ok.clone()),
    ];
    let ba = vec![
        ("read_file".into(), json!({"path": "b.rs", "start_line": 1}), ok.clone()),
        ("read_file".into(), json!({"path": "a.rs", "start_line": 1}), ok.clone()),
    ];
    assert_eq!(guard.observe_batch_verdict(&ab), crate::LoopGuardVerdict::Continue);
    assert_eq!(guard.observe_batch_verdict(&ba), crate::LoopGuardVerdict::Continue);
    assert!(matches!(
        guard.observe_batch_verdict(&ab),
        crate::LoopGuardVerdict::Remind(r) if r.tag == "loop_guard"
    ));
    for _ in 0..2 {
        assert!(matches!(
            guard.observe_batch_verdict(&ba),
            crate::LoopGuardVerdict::Remind(_)
        ));
    }
    assert!(matches!(
        guard.observe_batch_verdict(&ab),
        crate::LoopGuardVerdict::TerminateNoProgress(msg) if msg.contains("circuit breaker")
    ));

    // 2. InvestigationIdentity: drifting line-range scans & alternating A->B->A->B caught!
    let mut inv_guard = LoopGuard::default();
    let id_a = crate::investigation_identity("read_file", &json!({"path": "./src/lib.rs", "start_line": 1, "end_line": 50})).unwrap();
    let id_a2 = crate::investigation_identity("read_file", &json!({"path": "src/lib.rs", "start_line": 51, "end_line": 100})).unwrap();
    assert_eq!(id_a, id_a2);

    // Seed A and B
    let mk = |path: &str, start: u64| {
        vec![("read_file".into(), json!({"path": path, "start_line": start}), ok.clone())]
    };
    assert_eq!(inv_guard.observe_batch_verdict(&mk("a.rs", 1)), crate::LoopGuardVerdict::Continue);
    assert_eq!(inv_guard.observe_batch_verdict(&mk("b.rs", 1)), crate::LoopGuardVerdict::Continue);
    // Alternating A -> B -> A -> B -> A -> B with drifting line ranges
    assert_eq!(inv_guard.observe_batch_verdict(&mk("a.rs", 50)), crate::LoopGuardVerdict::Continue);
    assert_eq!(inv_guard.observe_batch_verdict(&mk("b.rs", 50)), crate::LoopGuardVerdict::Continue);
    assert!(matches!(
        inv_guard.observe_batch_verdict(&mk("a.rs", 100)),
        crate::LoopGuardVerdict::Remind(r) if r.tag == "investigation_stall"
    ));
    assert!(matches!(
        inv_guard.observe_batch_verdict(&mk("b.rs", 100)),
        crate::LoopGuardVerdict::Remind(r) if r.tag == "investigation_stall"
    ));
    assert!(matches!(
        inv_guard.observe_batch_verdict(&mk("a.rs", 150)),
        crate::LoopGuardVerdict::Remind(r) if r.tag == "investigation_stall"
    ));
    assert!(matches!(
        inv_guard.observe_batch_verdict(&mk("b.rs", 150)),
        crate::LoopGuardVerdict::TerminateNoProgress(msg) if msg.contains("investigation")
    ));

    // 3. Hard circuit breaker terminates AgentEngine::run cleanly even when max_steps == 0!
    struct InfiniteLoopCaller;
    impl ModelCaller for InfiniteLoopCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            Ok(NormalizedModelResponse {
                response_id: Some("loop".into()),
                response_model: Some("mock".into()),
                content: String::new(),
                reasoning: None,
                tool_calls: vec![ModelToolCall {
                    call_id: "c_loop".into(),
                    name: "read_file".into(),
                    arguments: json!({"path": "a.txt"}),
                }],
                stop_reason: ModelStopReason::ToolCalls,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
    let store = Store::open_in_memory().unwrap();
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        Arc::new(InfiniteLoopCaller),
    );
    let ctx = ToolContext::new(dir.path());
    let res = engine
        .run(
            &ctx,
            "Read a.txt forever",
            AgentRunConfig {
                session_id: Some("sess_cb".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![FrozenSystemBlock {
                    id: "sys".into(),
                    text: "System".into(),
                }],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 0, // unlimited steps!
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();
    assert_eq!(res.steps, 6, "circuit breaker must stop after 6 identical batches");
    assert!(!res.cancelled);
    assert_eq!(res.stop_reason.as_deref(), Some("no_progress"));
    assert!(
        res.final_text.contains("No-progress circuit breaker triggered"),
        "expected structured no-progress summary, got: {}",
        res.final_text
    );
}

#[test]
fn cancellation_fallbacks_code_mode_dispatcher_and_plan_mode_durable_grants() {
    // 1. ModelCaller::call_cancellable exits cleanly on LlmError::Cancelled
    struct CancelAwareCaller {
        seen_cancel_flag: Mutex<bool>,
        store: Store,
    }
    impl ModelCaller for CancelAwareCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            unreachable!("call_cancellable should be invoked")
        }
        fn call_cancellable(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            call_params: &nola_llm::CallParams,
            _stream: bool,
            on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            *self.seen_cancel_flag.lock().unwrap() =
                call_params.cancel.is_some() && call_params.on_stream_reset.is_some();
            on_delta(ModelStreamDelta::Text("discard retry fragment".into()));
            call_params.on_stream_reset.as_ref().unwrap()();
            on_delta(ModelStreamDelta::Reasoning("partial reasoning".into()));
            on_delta(ModelStreamDelta::Text("surviving fragment".into()));
            self.store
                .set_kv(
                    "cancel_requested:sess_cancel",
                    &json!({"requested_at_ms": nola_types::now_ms()}),
                )
                .unwrap();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while !call_params
                .cancel
                .as_ref()
                .unwrap()
                .load(std::sync::atomic::Ordering::Acquire)
            {
                assert!(
                    std::time::Instant::now() < deadline,
                    "host cancellation never reached the active call"
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(LlmError::Cancelled)
        }
    }

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("note.txt"), "hello_from_file").unwrap();
    let store = Store::open_in_memory().unwrap();
    let cancel_caller = Arc::new(CancelAwareCaller {
        seen_cancel_flag: Mutex::new(false),
        store: store.clone(),
    });
    let engine = AgentEngine::new(
        store.clone(),
        Arc::new(ToolRegistry::with_builtin_tools()),
        cancel_caller.clone(),
    );
    let ctx = ToolContext::new(dir.path());
    let cancel_res = engine
        .run(
            &ctx,
            "Cancel mid-flight",
            AgentRunConfig {
                session_id: Some("sess_cancel".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 4,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();
    assert!(cancel_res.cancelled);
    assert!(*cancel_caller.seen_cancel_flag.lock().unwrap());

    assert_eq!(cancel_res.final_text, "surviving fragment");
    let saved = store.get_kv("session_state:sess_cancel").unwrap().unwrap();
    let last = saved["history"].as_array().unwrap().last().unwrap();
    assert_eq!(last["content"], "surviving fragment");
    assert_eq!(last["reasoning"], "partial reasoning");

    // A loopback relay is external unless the Host attests every reachable model route.
    let primary = mock_route(ModelProtocol::OpenAiChat);
    let http = crate::HttpModelCaller::new(1).unwrap();
    assert!(http.discloses_externally(&primary));
    let http = http.with_local_runtime_verifier(|route| route.connection_id == "mock");
    assert!(!http.discloses_externally(&primary));
    let mut fallback = primary.clone();
    fallback.connection_id = "unverified-relay".into();
    assert!(http.with_fallbacks(vec![fallback]).discloses_externally(&primary));

    // 2. QuickJS `code_exec` host tool proxy runs through `ToolExecutionMiddleware` (Plan Mode + Policy enforced!)
    let session_id = "sess_plan_and_code";
    nola_store::conversation_access::bind_child(&store, session_id, "group-owner").unwrap();
    store.set_kv("conversation_access:group-owner",&json!(["web","memory"])).unwrap();
    let ns = crate::workspace_memory_namespace(dir.path());
    store.upsert_memory(&nola_types::MemoryItem {
        id:"restricted".into(), namespace: ns.clone(), title:"Inspect plan".into(), content:"hidden-recall-marker".into(),
        tags:vec![ns], created_at_ms:1, updated_at_ms:1,
    }).unwrap();
    crate::set_plan_mode(&store, session_id, true).unwrap();
    assert!(crate::is_plan_mode(&store, session_id));

    let planning = Arc::new(crate::PlanningState::default());
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_planning_tools(store.clone(), &planning, &mut reg);

    let code_caller = Arc::new(ScriptedCaller::new(vec![
        // Step 1: code_exec reads note.txt (allowed in Plan Mode) AND tries write_file (MUST be blocked by Plan Mode!)
        NormalizedModelResponse {
            response_id: Some("c1".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "js_1".into(),
                name: "code_exec".into(),
                arguments: json!({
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
                }),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        // Step 2: propose_agent_plan (allowed in Plan Mode!)
        NormalizedModelResponse {
            response_id: Some("c2".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "plan_1".into(),
                name: "propose_agent_plan".into(),
                arguments: json!({
                    "title": "Safe Migration Plan",
                    "content": "1. Edit note.txt\n2. Verify"
                }),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id:Some("stale-read".into()), response_model:Some("mock".into()), content:String::new(),reasoning:None,
            tool_calls:vec![ModelToolCall {call_id:"late-read".into(), name:"read_file".into(),arguments:json!({"path":"note.txt"})}],
            stop_reason:ModelStopReason::ToolCalls, usage:Default::default(), continuation:None,
        },
        // Step 3: done
        NormalizedModelResponse {
            response_id: Some("c3".into()),
            response_model: Some("mock".into()),
            content: "Plan proposed.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));

    let engine2 = AgentEngine::new(store.clone(), Arc::new(reg), code_caller.clone())
        .with_source_delivery_check(|store, owner, source, _| {
            Ok(store.get_kv(&format!("revoked:{owner}:{source}"))?.is_none())
        });
    let run_res = engine2
        .run(
            &ctx,
            "Inspect and propose plan",
            AgentRunConfig {
                session_id: Some(session_id.into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![FrozenSystemBlock::from_conversation_source("doc", "synthetic reference".into())],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false, // KV plan_mode overrides!
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 6,
                force_tool_set: ForceToolSet::All,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: true,
                inbox: None,
            },
            |ev| {
                if matches!(ev, crate::AgentEvent::ToolStarted{ref call_id,..} if call_id == "late-read") {
                    store.set_kv("conversation_access:group-owner", &json!(["files","web","memory"])).unwrap();
                    store.set_kv(&format!("revoked:{session_id}:doc"), &json!(true)).unwrap();
                }
            },
        )
        .unwrap();
    assert_eq!(run_res.final_text, "Plan proposed.");
    assert!(!dir.path().join("blocked.txt").exists(), "Plan Mode must block write_file inside code_exec");

    // Verify JS returned read_file content and caught plan_mode_blocked error
    let captured = code_caller.captured.lock().unwrap();
    assert!(captured[0].frozen_system_prefix.iter().any(|b| b.conversation_source_id() == Some("doc")));
    assert!(captured.last().unwrap().frozen_system_prefix.iter().all(|b| b.conversation_source_id().is_none()));
    let js_tool_msg = captured[1]
        .history
        .iter()
        .find_map(|m| match m {
            HistoryMessage::Tool { tool_name, payload, .. } if tool_name == "code_exec" => {
                Some(payload.to_model_value())
            }
            _ => None,
        })
        .expect("expected code_exec tool result");
    assert!(!captured[0].prefix_stable_tools.iter().any(|s|s.name=="web_fetch"));
    assert!(!captured[0].ephemeral_tail_reminders.iter().any(|r|r.tag=="recalled_memory"));
    assert_eq!(js_tool_msg["result"]["webVisible"],false);
    assert_eq!(js_tool_msg["result"]["webFound"],false);
    let web_err = js_tool_msg["result"]["webError"].as_str().unwrap();
    assert!(
        web_err.contains("conversation_access_denied")
            || web_err.contains("not allowed in this code_exec context"),
        "unexpected webError: {web_err}"
    );
    let last = captured.last().unwrap();
    assert!(!last.prefix_stable_tools.iter().any(|s|s.name=="read_file"));
    assert!(last.history.iter().any(|m| matches!(m,HistoryMessage::Tool{call_id,is_error:true,payload,..} if call_id=="late-read" && payload.to_model_string().contains("conversation_access_denied"))));
    assert_eq!(js_tool_msg["result"]["hasTools"], true);
    assert!(js_tool_msg["result"]["content"].as_str().unwrap().contains("hello_from_file"));
    assert!(js_tool_msg["result"]["blocked"].as_str().unwrap().contains("plan_mode_blocked"));

    // Verify versioned plan JSON & approve_agent_plan
    let plan = crate::load_session_plan(&store, session_id);
    assert_eq!(plan["revision"], 1);
    assert!(plan["previous_revision"].is_null());
    assert_eq!(plan["status"], "proposed");
    assert_eq!(plan["content"], "1. Edit note.txt\n2. Verify");

    let approved = crate::approve_agent_plan(&store, session_id).unwrap();
    assert_eq!(approved["status"], "approved");
    assert!(!crate::is_plan_mode(&store, session_id));

    // Only a distinct session decision survives a call or a restart.
    let approval_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let approval_calls_cb = Arc::clone(&approval_calls);
    let mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy {
            profile: PermissionProfile::Cautious,
            ..Default::default()
        }, // Cautious
        HookRunner::default(),
        Some(Arc::new(move |_spec, _args, _reason| {
            approval_calls_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            true
        })),
    )
    .with_persistence(store.clone(), "sess_grant_test");
    let reg_std = ToolRegistry::with_builtin_tools();
    std::fs::write(ctx.workspace_root.join("approved.txt"), "v0").unwrap();
    let _ = reg_std.execute("read_file", &ctx, json!({"path": "approved.txt"}));
    let out1 = mw.execute(
        &reg_std,
        &ctx,
        "write_file",
        json!({"path": "approved.txt", "content": "v1"}),
    );
    assert!(!out1.result.is_error);
    assert_eq!(approval_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

    let args = json!({"path": "approved.txt", "content": "v2"});
    assert!(!mw.execute(&reg_std, &ctx, "write_file", args.clone()).result.is_error);
    assert_eq!(approval_calls.load(std::sync::atomic::Ordering::SeqCst), 2);
    let old = crate::DurablePermissionGrant::for_approval(Some("sess_grant_test".into()),
        &ctx.workspace_root, "write_file", crate::policy::primary_resource_pattern("write_file", &args, &ctx.workspace_root));
    store.put_module_record("permission_grant", &old.id, &old).unwrap();
    assert!(crate::load_active_permission_grants(&store, "sess_grant_test", &ctx.workspace_root).is_empty());
    crate::policy::persist_session_target_approval(&store, "sess_grant_test", &ctx.workspace_root, "write_file", &args).unwrap();

    // Reload grants into a fresh EffectivePolicy (Cautious) with NO approval callback -> must be Allowed!
    let mut reloaded_policy = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };
    reloaded_policy.apply_durable_grants(&store, "sess_grant_test", &ctx.workspace_root);
    let mw2 = crate::ToolExecutionMiddleware::new(reloaded_policy, HookRunner::default(), None);
    let out2 = mw2.execute(
        &reg_std,
        &ctx,
        "write_file",
        json!({"path": "approved.txt", "content": "v2"}),
    );
    assert!(!out2.result.is_error, "durable permission grant must auto-allow on reload");
}

#[test]
fn compaction_reasoning_none_lineage_and_loop_breaker() {
    // 1. Compaction summary request sets reasoning_effort="none", thinking_budget=Some(0), max_output_tokens=2048
    struct InspectCompactionCaller {
        captured_route: Mutex<Option<ModelRouteConfig>>,
        captured_req: Mutex<Option<StructuredModelRequest>>,
        captured_params: Mutex<Option<nola_llm::CallParams>>,
    }
    impl ModelCaller for InspectCompactionCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            unreachable!()
        }
        fn call_cancellable(
            &self,
            route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            call_params: &nola_llm::CallParams,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            if req
                .frozen_system_prefix
                .iter()
                .any(|b| b.id == "compaction_summarizer")
            {
                *self.captured_route.lock().unwrap() = Some(route.clone());
                *self.captured_req.lock().unwrap() = Some(req.clone());
                *self.captured_params.lock().unwrap() = Some(call_params.clone());
                return Ok(NormalizedModelResponse {
                    response_id: Some("sum".into()),
                    response_model: Some("mock".into()),
                    content: "Concise summary".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                });
            }
            Ok(NormalizedModelResponse {
                response_id: Some("main".into()),
                response_model: Some("mock".into()),
                content: "Done.".into(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let mut history = Vec::new();
    for i in 0..10 {
        history.push(HistoryMessage::User {
            content: format!("Step {i}: {}", "data ".repeat(400)),
            media: vec![],
        });
        history.push(HistoryMessage::Assistant {
            content: format!("Ack {i}: {}", "resp ".repeat(400)),
            reasoning: Some("thought ".repeat(200)),
            tool_calls: vec![],
            continuation: None,
        });
    }
    let mut hist_clone = history.clone();
    let report = compact_history(
        &mut hist_clone,
        ContextBudget::for_window(8_192, false),
        0,
        None,
    );
    let lineage = report.lineage.expect("expected CompactionSummaryMetadata lineage");
    assert_eq!(lineage.start_index, 0);
    assert!(lineage.message_count >= 2);
    assert_eq!(lineage.end_index, lineage.message_count);
    assert_eq!(lineage.source_sha256.len(), 64);

    // Trigger LLM summarizer through AgentEngine::run with a reasoning route
    let mut reasoning_route = mock_route(ModelProtocol::OpenAiChat);
    reasoning_route.context_window = 8_192;
    reasoning_route.capabilities.reasoning = true;
    reasoning_route.reasoning_effort = Some("high".into());
    store
        .set_kv(
            "session_state:sess_comp_route",
            &json!({
                "history": history,
                "policy": EffectivePolicy::default(),
                "activated_tools": []
            }),
        )
        .unwrap();
    let caller = Arc::new(InspectCompactionCaller {
        captured_route: Mutex::new(None),
        captured_req: Mutex::new(None),
        captured_params: Mutex::new(None),
    });
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        caller.clone(),
    );
    let ctx = ToolContext::new(dir.path());
    let _ = engine
        .run(
            &ctx,
            "Continue",
            AgentRunConfig {
                session_id: Some("sess_comp_route".into()),
                resume: true,
                route: reasoning_route,
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 2,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();
    let sum_route = caller.captured_route.lock().unwrap().clone().expect("summarizer called");
    let sum_req = caller.captured_req.lock().unwrap().clone().unwrap();
    let sum_params = caller.captured_params.lock().unwrap().clone().unwrap();
    assert!(sum_req.frozen_system_prefix[0].text.contains("halve the entire prior request"));
    assert!(sum_req.max_output_tokens <= 2048);
    assert_eq!(sum_route.reasoning_effort.as_deref(), Some("none"));
    assert!(!sum_route.capabilities.reasoning);
    assert_eq!(sum_req.max_output_tokens, 2_048);
    assert_eq!(sum_params.generation.thinking_budget, Some(0));

    // 2. CompactionLoopBreaker blocks after 3 low-yield (<15%) compactions and resets on >=15% savings
    let mut breaker = crate::CompactionLoopBreaker::default();
    assert!(!breaker.record_attempt(1_000, 950)); // 5% -> streak 1
    assert!(!breaker.record_attempt(1_000, 900)); // 10% -> streak 2
    assert!(!breaker.record_attempt(1_000, 800)); // 20% -> reset to 0!
    assert_eq!(breaker.consecutive_compactions, 0);
    assert!(!breaker.record_attempt(1_000, 950)); // 1
    assert!(!breaker.record_attempt(1_000, 900)); // 2
    assert!(breaker.record_attempt(1_000, 860));  // 3 -> blocked!
    assert!(breaker.is_blocked());
}

#[test]
fn subagents_parallel_wait_worktree_watchdog_reconcile_inbox_and_tool_factory() {
    let dir = tempfile::tempdir().unwrap();
    // Initialize a real git repo in temp dir so we can test git worktree isolation!
    let run_git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(&["init"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);
    std::fs::write(dir.path().join("README.md"), "init\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "initial"]);

    // Custom tool injected via `with_tool_factory`
    struct CustomEchoTool;
    impl nola_tools::ToolHandler for CustomEchoTool {
        fn spec(&self) -> nola_types::ToolSpec {
            nola_types::ToolSpec {
                schema: nola_types::ToolSchema {
                    name: "custom_echo".into(),
                    description: "Echo custom value".into(),
                    parameters: json!({"type": "object", "properties": {"msg": {"type": "string"}}}),
                },
                tier: nola_types::ToolTier::Core,
                domain: nola_types::CapabilityDomain::System,
                read_only: true,
            }
        }
        fn execute(&self, _ctx: &ToolContext, args: serde_json::Value) -> nola_types::ToolExecutionResult {
            let msg = args.get("msg").and_then(|v| v.as_str()).unwrap_or("");
            nola_types::ToolExecutionResult::ok_text(format!("ECHO:{msg}"))
        }
    }

    let store = Store::open_in_memory().unwrap();
    let parent_inbox = Arc::new(Mutex::new(Vec::<String>::new()));

    // Seed an orphaned "running" task to verify `reconcile_orphaned_tasks()`
    store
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
        // Task 1: invokes inherited `custom_echo` tool inside its worktree, then finishes
        NormalizedModelResponse {
            response_id: Some("w1".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "e1".into(),
                name: "custom_echo".into(),
                arguments: json!({"msg": "inherited"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("w2".into()),
            response_model: Some("mock".into()),
            content: "Task 1 done.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
        // Task 2: finishes immediately
        NormalizedModelResponse {
            response_id: Some("w3".into()),
            response_model: Some("mock".into()),
            content: "Task 2 done.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));

    let mgr = Arc::new(
        crate::SubagentManager::new(store.clone(), caller.clone())
            .with_parent_inbox(Arc::clone(&parent_inbox))
            .with_tool_factory(Arc::new(|_ws| {
                let mut r = ToolRegistry::with_builtin_tools();
                r.register(Arc::new(CustomEchoTool));
                r
            })),
    );
    assert_eq!(mgr.reconcile_orphaned_tasks(), 1);
    assert_eq!(
        mgr.read("task_orphan1").unwrap().status,
        crate::TaskStatus::Interrupted
    );

    mgr.configure_parent(
        mock_route(ModelProtocol::OpenAiChat),
        EffectivePolicy {
            profile: PermissionProfile::AllowAll,
            workspace_trusted: true,
            network_allowed: true,
            rules: vec![],
            plan_mode: false,
        },
    );

    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&mgr, &mut reg);
    let ctx = ToolContext::new(dir.path());
    mgr.set_parent_inbox_for(&ctx.session_id, Arc::clone(&parent_inbox));

    // Spawn 2 background tasks, task 1 with isolated git worktree!
    let s1 = reg.execute(
        "spawn_agent",
        &ctx,
        json!({"role": "Worker1", "prompt": "Echo", "background": true, "worktree": true}),
    );
    assert!(!s1.is_error, "spawn_agent worktree failed: {:?}", s1.payload);
    let s1_val = s1.payload.to_model_value();
    let tid1 = s1_val["task_id"].as_str().unwrap().to_string();
    let wt_path = s1_val["worktree_path"].as_str().expect("expected worktree_path");
    let wt_branch = s1_val["branch"].as_str().expect("expected branch");
    assert!(wt_branch.starts_with("nola-task-"));
    assert!(std::path::Path::new(wt_path).exists());

    let s2 = reg.execute(
        "spawn_agent",
        &ctx,
        json!({"role": "Worker2", "prompt": "Quick", "background": true}),
    );
    assert!(!s2.is_error);
    let tid2 = s2.payload.to_model_value()["task_id"].as_str().unwrap().to_string();

    // Parallel wait with task_ids + wait_mode="all" via Condvar!
    let waited = reg.execute(
        "task_control",
        &ctx,
        json!({"action": "wait", "task_ids": [tid1, tid2], "wait_mode": "all", "wait_ms": 5000}),
    );
    assert!(!waited.is_error, "parallel wait failed: {:?}", waited.payload);
    let wv = waited.payload.to_model_value();
    assert_eq!(wv["completed_count"], 2);
    assert_eq!(wv["total"], 2);

    // Reactive parent inbox received completion notifications for both background tasks!
    let inbox_msgs = parent_inbox.lock().unwrap();
    assert_eq!(inbox_msgs.len(), 2);
    assert!(inbox_msgs.iter().any(|m| m.contains(&tid1)));
    assert!(inbox_msgs.iter().any(|m| m.contains(&tid2)));

    // Stopping unmodified worktree cleans it up!
    let _ = mgr.stop(&tid1).unwrap();
    assert!(!std::path::Path::new(wt_path).exists());
}

#[test]
fn full_json_schema_validation_and_verification_closure_tracking() {
    // 1. Recursive JSON schema validation (`type`, `required`, `properties`, `enum`, `additionalProperties`, `items`)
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
                    "properties": {
                        "name": { "type": "string" }
                    },
                    "additionalProperties": false
                }
            }
        }
    });
    assert!(crate::validate_json_output(
        r#"{"status":"ok","count":3,"items":[{"name":"a"},{"name":"b"}]}"#,
        &schema
    )
    .is_ok());
    // Reject bad enum
    assert!(crate::validate_json_output(
        r#"{"status":"bad","items":[]}"#,
        &schema
    )
    .is_err());
    // Reject additionalProperties
    assert!(crate::validate_json_output(
        r#"{"status":"ok","items":[],"extra":1}"#,
        &schema
    )
    .is_err());
    // Reject bad array item
    assert!(crate::validate_json_output(
        r#"{"status":"ok","items":[{"name":123}]}"#,
        &schema
    )
    .is_err());
    // Reject non-integer for integer field
    assert!(crate::validate_json_output(
        r#"{"status":"ok","count":1.5,"items":[]}"#,
        &schema
    )
    .is_err());

    // 2. Verification closure tracks modified ResourceEffect versions and subsequent checks
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = ToolContext::new(dir.path());
    ctx.sandbox_mode = SandboxMode::Disabled;
    let store = Store::open_in_memory().unwrap();
    let caller = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("v1".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "w1".into(),
                name: "write_file".into(),
                arguments: json!({"path": "out.txt", "content": "hello"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("v2".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "b1".into(),
                name: "bash".into(),
                arguments: json!({"command": "test -f out.txt"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("v3".into()),
            response_model: Some("mock".into()),
            content: "Verified.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let engine = AgentEngine::new(
        store.clone(),
        Arc::new(ToolRegistry::with_builtin_tools()),
        caller,
    );
    let res = engine
        .run(
            &ctx,
            "Write and verify out.txt",
            AgentRunConfig {
                session_id: Some("sess_verify".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 5,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();
    let summary = res.verification.expect("expected verification summary");
    assert_eq!(summary.modified_files.len(), 1);
    assert!(summary.modified_files[0].verified_after_edit);
    assert!(summary.all_modified_verified);
    assert_eq!(summary.verification_checks.len(), 1);
    assert!(summary.verification_checks[0].passed);
    assert!(store.get_kv("turn_verification:sess_verify").unwrap().is_some());
}

#[test]
fn subagent_watchdog_timeout_wait_any_and_modified_worktree_preserved() {
    struct CancellableSlowCaller;
    impl ModelCaller for CancellableSlowCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            unreachable!()
        }
        fn call_cancellable(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            call_params: &nola_llm::CallParams,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::time::Instant::now() < deadline {
                if call_params
                    .cancel
                    .as_ref()
                    .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
                {
                    return Err(LlmError::Cancelled);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            Ok(NormalizedModelResponse {
                response_id: Some("late".into()),
                response_model: Some("mock".into()),
                content: "Too late".into(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let run_git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success());
    };
    run_git(&["init"]);
    run_git(&["config", "user.email", "test@example.com"]);
    run_git(&["config", "user.name", "Test"]);
    std::fs::write(dir.path().join("base.txt"), "base\n").unwrap();
    run_git(&["add", "."]);
    run_git(&["commit", "-m", "init"]);

    let store = Store::open_in_memory().unwrap();
    let mgr = Arc::new(crate::SubagentManager::new(
        store.clone(),
        Arc::new(CancellableSlowCaller),
    ));
    mgr.configure_parent(
        mock_route(ModelProtocol::OpenAiChat),
        EffectivePolicy {
            profile: PermissionProfile::AllowAll,
            workspace_trusted: true,
            network_allowed: true,
            rules: vec![],
            plan_mode: false,
        },
    );
    let ctx = ToolContext::new(dir.path());
    let snap = mgr
        .spawn_with_full_options(
            &ctx,
            "WatchdogTest".into(),
            String::new(),
            "Run slow".into(),
            true,
            4,
            crate::SubagentSpawnOptions {
                worktree: true,
                timeout_secs: Some(1),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        nola_store::conversation_access::lineage(&store, &snap.session_id).unwrap(),
        vec![snap.session_id.clone(), ctx.session_id.clone()]
    );
    let wt_path = snap.worktree_path.clone().expect("expected worktree");
    // Modify a file inside the worktree so explicit `stop` MUST preserve it for integration!
    std::fs::write(std::path::Path::new(&wt_path).join("work.txt"), "changes\n").unwrap();

    // Wait via wait_many(WaitMode::Any) — watchdog fires at ~1s and cancels the task!
    let done = mgr
        .wait_many(&[snap.task_id.clone()], crate::WaitMode::Any, 4_000)
        .unwrap();
    assert_eq!(done.len(), 1);
    assert_eq!(done[0].status, crate::TaskStatus::Failed);
    assert!(done[0]
        .error
        .as_deref()
        .unwrap_or("")
        .contains("watchdog timeout"));

    // Explicit stop preserves modified worktree
    let _ = mgr.stop(&snap.task_id).unwrap();
    assert!(
        std::path::Path::new(&wt_path).exists(),
        "modified worktree must be preserved on stop"
    );
}

#[test]
fn list_experts_tool_and_nola_internal_state_bash_guard_work() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    store
        .put_module_record(
            "expert_peer",
            "exp-leijun",
            &json!({
                "id": "exp-leijun",
                "name": "雷军",
                "role": "specialist",
                "description": "小米创始人",
                "system_prompt": "",
                "availability": "active",
                "allowed_tools": [],
                "updated_at_ms": 1795794933650i64
            }),
        )
        .unwrap();

    // 1. list_experts tool exposes saved ExpertPeer personas without shell probing
    let caller: Arc<dyn ModelCaller> = Arc::new(ScriptedCaller::new(vec![]));
    let mgr = Arc::new(crate::SubagentManager::new(store.clone(), caller));
    let mut registry = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&mgr, &mut registry);
    let list_tool = registry.get("list_experts").expect("list_experts registered");
    let ctx = ToolContext::new(dir.path());
    let res = list_tool.execute(&ctx, json!({}));
    assert!(!res.is_error);
    let payload_str = serde_json::to_string(&res.payload).unwrap();
    assert!(payload_str.contains("雷军"), "expected 雷军 in list_experts payload: {payload_str}");

    // 2. bash probing ~/.nola or Application Support/Nola/State/nola-v4.db is flagged sensitive
    assert!(crate::policy::bash_command_sensitive_reason("ls ~/.nola").is_some());
    assert!(crate::policy::bash_command_sensitive_reason(
        r#"cd "/Users/me/Library/Application Support/Nola"; sqlite3 State/nola-v4.db ".tables""#
    )
    .is_some());
    assert!(crate::policy::bash_command_sensitive_reason("cargo test --lib").is_none());

    // 3. Approving a sensitive bash command does NOT persist a durable permission_grant
    let mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy::default(),
        HookRunner::default(),
        Some(Arc::new(|_, _, _| true)),
    )
    .with_persistence(store.clone(), "sess-sensitive");
    let _ = mw.execute(
        &registry,
        &ctx,
        "bash",
        json!({"command": "echo sqlite3 State/nola-v4.db"}),
    );
    let grants = store
        .list_module_records::<serde_json::Value>("permission_grant")
        .unwrap_or_default();
    assert!(
        grants.is_empty(),
        "sensitive bash commands must never persist durable permission_grant records"
    );
}

#[test]
fn resume_honors_permission_profile_upgrade_and_downgrade() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let ctx = ToolContext::new(dir.path());
    let sid = "sess-perm-switch";

    let make_cfg = |resume: bool, profile: PermissionProfile| AgentRunConfig {
        session_id: Some(sid.into()),
        resume,
        route: mock_route(ModelProtocol::OpenAiChat),
        frozen_system_blocks: vec![],
        host_capabilities: HostCapabilities {
            interactive_user_input: false,
            network_allowed: true,
        },
        policy: EffectivePolicy {
            profile,
            workspace_trusted: profile == PermissionProfile::AllowAll,
            network_allowed: true,
            rules: vec![],
            plan_mode: false,
        },
        hooks: HookRunner::default(),
        approval: None,
        max_steps: 6,
        force_tool_set: ForceToolSet::Auto,
        stream: false,
        json_schema: None,
        cancel: Arc::new(AtomicBool::new(false)),
        auto_recall_memory: false,
        inbox: None,
    };

    // Turn 1: starts in Cautious (workspace_trusted = false), plain text reply.
    let caller1 = Arc::new(ScriptedCaller::new(vec![NormalizedModelResponse {
        response_id: Some("r1".into()),
        response_model: Some("mock".into()),
        content: "turn1 ok".into(),
        reasoning: None,
        tool_calls: vec![],
        stop_reason: ModelStopReason::Stop,
        usage: TokenUsage::default(),
        continuation: None,
    }]));
    let eng1 = AgentEngine::new(store.clone(), Arc::clone(&registry), caller1);
    eng1.run(&ctx, "hello", make_cfg(false, PermissionProfile::Cautious), |_| {})
        .unwrap();

    // Turn 2: resumes with AllowAll (workspace_trusted = true) and runs bash with approval=None.
    // Must execute cleanly without being blocked by the stale Cautious policy from Turn 1!
    let caller2 = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("r2a".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "tc-bash-allow".into(),
                name: "bash".into(),
                arguments: json!({"command": "echo PERM_UPGRADE_OK"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("r2b".into()),
            response_model: Some("mock".into()),
            content: "done".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let eng2 = AgentEngine::new(store.clone(), Arc::clone(&registry), caller2);
    let mut bash_errored_on_allow = None;
    eng2.run(
        &ctx,
        "run bash",
        make_cfg(true, PermissionProfile::AllowAll),
        |ev| {
            if let crate::AgentEvent::ToolFinished { name, is_error, .. } = ev {
                if name == "bash" {
                    bash_errored_on_allow = Some(is_error);
                }
            }
        },
    )
    .unwrap();
    assert_eq!(
        bash_errored_on_allow,
        Some(false),
        "upgrading session from Cautious to AllowAll on resume must execute bash without blocking"
    );

    // Turn 3: resumes switched back to Cautious with approval=None -> bash must be blocked again!
    // Old v2 runs could copy one-time approvals into their saved effective policy.
    let state_key = format!("session_state:{sid}");
    let mut old_state = store.get_kv(&state_key).unwrap().unwrap();
    let target = crate::policy::primary_resource_pattern("bash", &json!({"command":"echo SHOULD_ASK"}), dir.path());
    let old_grant = crate::DurablePermissionGrant::for_approval(Some(sid.into()), dir.path(), "bash", target);
    old_state["policy"]["rules"] = json!([old_grant.rule]);
    store.set_kv(&state_key, &old_state).unwrap();
    let caller3 = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("r3a".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "tc-bash-deny".into(),
                name: "bash".into(),
                arguments: json!({"command": "echo SHOULD_ASK > should_ask.txt"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("r3b".into()),
            response_model: Some("mock".into()),
            content: "blocked".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let eng3 = AgentEngine::new(store.clone(), Arc::clone(&registry), caller3);
    let mut bash_errored_on_cautious = None;
    eng3.run(
        &ctx,
        "run bash cautious",
        make_cfg(true, PermissionProfile::Cautious),
        |ev| {
            if let crate::AgentEvent::ToolFinished { name, is_error, .. } = ev {
                if name == "bash" {
                    bash_errored_on_cautious = Some(is_error);
                }
            }
        },
    )
    .unwrap();
    assert_eq!(
        bash_errored_on_cautious,
        Some(true),
        "downgrading session from AllowAll back to Cautious on resume must block unapproved bash"
    );
}

#[test]
fn real_scenario_oversized_read_file_spill_and_tool_output_recovery_on_uuid_session() {
    // Regresses the real `unknown output_id` bug when `AgentRunConfig::session_id` is a UUID
    // while `ToolContext` starts with default `"default"` session_id!
    let dir = tempfile::tempdir().unwrap();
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
    std::fs::write(dir.path().join("big_report.log"), &big_content).unwrap();

    struct SpillRecoveryCaller {
        captured: Mutex<Vec<StructuredModelRequest>>,
        step: Mutex<usize>,
    }
    impl ModelCaller for SpillRecoveryCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            self.captured.lock().unwrap().push(req.clone());
            let mut s = self.step.lock().unwrap();
            *s += 1;
            match *s {
                1 => Ok(NormalizedModelResponse {
                    response_id: Some("sp1".into()),
                    response_model: Some("mock".into()),
                    content: String::new(),
                    reasoning: None,
                    tool_calls: vec![ModelToolCall {
                        call_id: "call_read_big".into(),
                        name: "read_file".into(),
                        arguments: json!({"path": "big_report.log", "start_line": 1, "end_line": 900}),
                    }],
                    stop_reason: ModelStopReason::ToolCalls,
                    usage: TokenUsage::default(),
                    continuation: None,
                }),
                2 => {
                    // Extract real `output_id` from spilled read_file result in history!
                    let output_id = req
                        .history
                        .iter()
                        .rev()
                        .find_map(|m| match m {
                            HistoryMessage::Tool {
                                tool_name, payload, ..
                            } if tool_name == "read_file" => {
                                let v = payload.to_model_value();
                                assert_eq!(v["spilled"], json!(true));
                                v["output_id"].as_str().map(ToString::to_string)
                            }
                            _ => None,
                        })
                        .expect("expected spilled read_file output_id in history");
                    // `tool_output` must have been auto-activated into `prefix_stable_tools`!
                    assert!(
                        req.prefix_stable_tools.iter().any(|t| t.name == "tool_output"),
                        "tool_output must be auto-activated after spill"
                    );
                    Ok(NormalizedModelResponse {
                        response_id: Some("sp2".into()),
                        response_model: Some("mock".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![
                            ModelToolCall {
                                call_id: "call_to_read".into(),
                                name: "tool_output".into(),
                                arguments: json!({
                                    "action": "read",
                                    "output_id": output_id,
                                    "start_line": 448,
                                    "end_line": 456
                                }),
                            },
                            ModelToolCall {
                                call_id: "call_to_search".into(),
                                name: "tool_output".into(),
                                arguments: json!({
                                    "action": "search",
                                    "output_id": output_id,
                                    "pattern": "NEEDLE_SECRET_777"
                                }),
                            },
                        ],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
                _ => Ok(NormalizedModelResponse {
                    response_id: Some("sp3".into()),
                    response_model: Some("mock".into()),
                    content: "Recovered MARKER_MIDDLE_450 and NEEDLE_SECRET_777.".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                }),
            }
        }
    }

    let caller = Arc::new(SpillRecoveryCaller {
        captured: Mutex::new(Vec::new()),
        step: Mutex::new(0),
    });
    let store = Store::open_in_memory().unwrap();
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        caller.clone(),
    );

    // Intentionally leave ctx.session_id as default ("default") while passing UUID in AgentRunConfig!
    let mut ctx = ToolContext::new(dir.path());
    ctx.output_store = Arc::new(nola_tools::OutputStore::new(dir.path().join("spill_dir")));

    let mut tool_outcomes: Vec<(String, String, bool)> = Vec::new();
    let res = engine
        .run(
            &ctx,
            "Read big_report.log and inspect middle & secret needle",
            AgentRunConfig {
                session_id: Some("80C7E14C-7A1B-4F32-9D2E-5566778899AA".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 6,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |ev| {
                if let crate::AgentEvent::ToolFinished {
                    call_id,
                    name,
                    is_error,
                    ..
                } = ev
                {
                    tool_outcomes.push((call_id, name, is_error));
                }
            },
        )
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

    // Verify exact recovered payloads passed to step 3
    let reqs = caller.captured.lock().unwrap();
    assert_eq!(reqs.len(), 3);
    let read_res = reqs[2]
        .history
        .iter()
        .find_map(|m| match m {
            HistoryMessage::Tool {
                call_id, payload, ..
            } if call_id == "call_to_read" => Some(payload.to_model_value()),
            _ => None,
        })
        .unwrap();
    assert!(read_res["content"]
        .as_str()
        .unwrap()
        .contains("MARKER_MIDDLE_450"));

    let search_res = reqs[2]
        .history
        .iter()
        .find_map(|m| match m {
            HistoryMessage::Tool {
                call_id, payload, ..
            } if call_id == "call_to_search" => Some(payload.to_model_value()),
            _ => None,
        })
        .unwrap();
    assert_eq!(search_res["count"], 1);
    assert!(search_res["matches"][0]["text"]
        .as_str()
        .unwrap()
        .contains("NEEDLE_SECRET_777"));
}

#[test]
fn real_scenario_five_turn_permission_matrix_on_same_session() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let registry = Arc::new(ToolRegistry::with_builtin_tools());
    let mut ctx = ToolContext::new(dir.path());
    ctx.sandbox_mode = SandboxMode::Disabled;
    let sid = "sess-5turn-perm-matrix";

    let make_cfg = |resume: bool,
                    profile: PermissionProfile,
                    plan_mode: bool,
                    approval: Option<crate::ApprovalCallback>| AgentRunConfig {
        session_id: Some(sid.into()),
        resume,
        route: mock_route(ModelProtocol::OpenAiChat),
        frozen_system_blocks: vec![],
        host_capabilities: HostCapabilities::default(),
        policy: EffectivePolicy {
            profile,
            workspace_trusted: profile == PermissionProfile::AllowAll,
            network_allowed: true,
            rules: vec![],
            plan_mode,
        },
        hooks: HookRunner::default(),
        approval,
        max_steps: 6,
        force_tool_set: ForceToolSet::Auto,
        stream: false,
        json_schema: None,
        cancel: Arc::new(AtomicBool::new(false)),
        auto_recall_memory: false,
        inbox: None,
    };

    // --- Turn 1: Cautious + approval=Deny -> bash denied ---
    let deny_count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let deny_count_cb = Arc::clone(&deny_count);
    let caller1 = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("t1a".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "t1_bash".into(),
                name: "bash".into(),
                arguments: json!({"command": "echo turn1_should_deny > turn1.txt"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("t1b".into()),
            response_model: Some("mock".into()),
            content: "Turn 1 denied.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let mut t1_events = Vec::new();
    AgentEngine::new(store.clone(), Arc::clone(&registry), caller1)
        .run(
            &ctx,
            "Run bash turn 1",
            make_cfg(
                false,
                PermissionProfile::Cautious,
                false,
                Some(Arc::new(move |_, _, _| {
                    deny_count_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    false
                })),
            ),
            |ev| {
                if let crate::AgentEvent::ToolFinished { call_id, is_error, .. } = ev {
                    t1_events.push((call_id, is_error));
                }
            },
        )
        .unwrap();
    assert_eq!(deny_count.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(t1_events, vec![("t1_bash".into(), true)]);

    // --- Turn 2: Cautious + one-time approvals -> safe and sensitive commands execute;
    //     sensitive bash (`ls ~/.nola`, `sqlite3 State/nola-v4.db`) STILL asks & NEVER persists durable grant! ---
    let asked_cmds: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let asked_cmds_cb = Arc::clone(&asked_cmds);
    let caller2 = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("t2a".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![
                ModelToolCall {
                    call_id: "t2_safe".into(),
                    name: "bash".into(),
                    arguments: json!({"command": "echo safe_ok > safe.txt"}),
                },
                ModelToolCall {
                    call_id: "t2_sens_1".into(),
                    name: "bash".into(),
                    arguments: json!({"command": "echo ls ~/.nola"}),
                },
                ModelToolCall {
                    call_id: "t2_sens_2".into(),
                    name: "bash".into(),
                    arguments: json!({"command": "echo sqlite3 State/nola-v4.db"}),
                },
            ],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("t2b".into()),
            response_model: Some("mock".into()),
            content: "Turn 2 complete.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let mut t2_events = Vec::new();
    AgentEngine::new(store.clone(), Arc::clone(&registry), caller2)
        .run(
            &ctx,
            "Run safe and sensitive bash",
            make_cfg(
                true,
                PermissionProfile::Cautious,
                false,
                Some(Arc::new(move |spec, args, _reason| {
                    if spec.schema.name == "bash" {
                        if let Some(cmd) = args.get("command").and_then(|v| v.as_str()) {
                            asked_cmds_cb.lock().unwrap().push(cmd.to_string());
                        }
                    }
                    true
                })),
            ),
            |ev| {
                if let crate::AgentEvent::ToolFinished { call_id, is_error, .. } = ev {
                    t2_events.push((call_id, is_error));
                }
            },
        )
        .unwrap();
    assert_eq!(
        t2_events,
        vec![
            ("t2_safe".into(), false),
            ("t2_sens_1".into(), false),
            ("t2_sens_2".into(), false),
        ]
    );
    assert!(dir.path().join("safe.txt").is_file());
    let asked = asked_cmds.lock().unwrap();
    assert_eq!(asked.len(), 3, "all 3 bash calls must ask in Turn 2: {asked:?}");
    let grants = store
        .list_module_records::<serde_json::Value>("permission_grant")
        .unwrap_or_default();
    assert!(grants.is_empty(), "One-time approvals must not create durable grants");

    // --- Turn 3: AllowAll + approval=None -> bash + write_file + edit_file ALL execute cleanly ---
    let caller3 = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("t3a".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![
                ModelToolCall {
                    call_id: "t3_bash".into(),
                    name: "bash".into(),
                    arguments: json!({"command": "echo allow_all_ok"}),
                },
                ModelToolCall {
                    call_id: "t3_write".into(),
                    name: "write_file".into(),
                    arguments: json!({"path": "t3.txt", "content": "hello_v1\n"}),
                },
                ModelToolCall {
                    call_id: "t3_edit".into(),
                    name: "edit_file".into(),
                    arguments: json!({"path": "t3.txt", "old_text": "hello_v1", "new_text": "hello_v2"}),
                },
            ],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("t3b".into()),
            response_model: Some("mock".into()),
            content: "Turn 3 done.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let mut t3_events = Vec::new();
    AgentEngine::new(store.clone(), Arc::clone(&registry), caller3)
        .run(
            &ctx,
            "Write and edit under AllowAll",
            make_cfg(true, PermissionProfile::AllowAll, false, None),
            |ev| {
                if let crate::AgentEvent::ToolFinished { call_id, is_error, .. } = ev {
                    t3_events.push((call_id, is_error));
                }
            },
        )
        .unwrap();
    assert_eq!(
        t3_events,
        vec![
            ("t3_bash".into(), false),
            ("t3_write".into(), false),
            ("t3_edit".into(), false),
        ]
    );
    assert_eq!(std::fs::read_to_string(dir.path().join("t3.txt")).unwrap(), "hello_v2\n");

    // --- Turn 4: PlanMode=true (even under AllowAll!) -> write_file & bash BLOCKED, read_file/glob/grep ALLOWED ---
    let caller4 = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("t4a".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![
                ModelToolCall {
                    call_id: "t4_read".into(),
                    name: "read_file".into(),
                    arguments: json!({"path": "t3.txt"}),
                },
                ModelToolCall {
                    call_id: "t4_glob".into(),
                    name: "glob".into(),
                    arguments: json!({"pattern": "*.txt"}),
                },
                ModelToolCall {
                    call_id: "t4_grep".into(),
                    name: "grep".into(),
                    arguments: json!({"pattern": "hello_v2"}),
                },
                ModelToolCall {
                    call_id: "t4_write_blocked".into(),
                    name: "write_file".into(),
                    arguments: json!({"path": "blocked_in_plan.txt", "content": "nope"}),
                },
                ModelToolCall {
                    call_id: "t4_bash_blocked".into(),
                    name: "bash".into(),
                    arguments: json!({"command": "echo should_be_blocked > blocked_bash.txt"}),
                },
            ],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("t4b".into()),
            response_model: Some("mock".into()),
            content: "Turn 4 plan mode enforced.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let mut t4_events = Vec::new();
    AgentEngine::new(store.clone(), Arc::clone(&registry), caller4)
        .run(
            &ctx,
            "Inspect in plan mode",
            make_cfg(true, PermissionProfile::AllowAll, true, None),
            |ev| {
                if let crate::AgentEvent::ToolFinished { call_id, is_error, .. } = ev {
                    t4_events.push((call_id, is_error));
                }
            },
        )
        .unwrap();
    assert_eq!(
        t4_events,
        vec![
            ("t4_read".into(), false),
            ("t4_glob".into(), false),
            ("t4_grep".into(), false),
            ("t4_write_blocked".into(), true),
            ("t4_bash_blocked".into(), true),
        ]
    );
    assert!(!dir.path().join("blocked_in_plan.txt").exists());

    // --- Turn 5: Back to Cautious, PlanMode=false, approval=None -> fresh bash blocked again ---
    let caller5 = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("t5a".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "t5_bash_blocked".into(),
                name: "bash".into(),
                arguments: json!({"command": "python3 -c 'print(123)'"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("t5b".into()),
            response_model: Some("mock".into()),
            content: "Turn 5 blocked.".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let mut t5_events = Vec::new();
    AgentEngine::new(store.clone(), Arc::clone(&registry), caller5)
        .run(
            &ctx,
            "Run bash again in Cautious",
            make_cfg(true, PermissionProfile::Cautious, false, None),
            |ev| {
                if let crate::AgentEvent::ToolFinished { call_id, is_error, .. } = ev {
                    t5_events.push((call_id, is_error));
                }
            },
        )
        .unwrap();
    assert_eq!(t5_events, vec![("t5_bash_blocked".into(), true)]);
}

#[test]
fn real_scenario_checkpoint_undo_redo_across_multi_file_create_edit_delete() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("keep.rs"), "pub fn ver() -> u32 { 1 }\n").unwrap();
    std::fs::write(dir.path().join("obsolete.rs"), "pub fn old() {}\n").unwrap();

    struct CheckpointCaller {
        step: Mutex<usize>,
        checkpoint_id: Mutex<String>,
        disk_after_edit: Mutex<Option<(String, bool, bool)>>,
        disk_after_restore: Mutex<Option<(String, bool)>>,
        disk_after_undo: Mutex<Option<(String, bool)>>,
        ws: std::path::PathBuf,
    }
    impl ModelCaller for CheckpointCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            let mut s = self.step.lock().unwrap();
            *s += 1;
            match *s {
                1 => Ok(NormalizedModelResponse {
                    response_id: Some("cp1".into()),
                    response_model: Some("mock".into()),
                    content: String::new(),
                    reasoning: None,
                    tool_calls: vec![
                        ModelToolCall {
                            call_id: "c_ckpt".into(),
                            name: "workspace_checkpoint".into(),
                            arguments: json!({"action": "create", "label": "pre-refactor"}),
                        },
                        ModelToolCall {
                            call_id: "c_read".into(),
                            name: "read_file".into(),
                            arguments: json!({"path": "keep.rs"}),
                        },
                    ],
                    stop_reason: ModelStopReason::ToolCalls,
                    usage: TokenUsage::default(),
                    continuation: None,
                }),
                2 => {
                    let cid = req
                        .history
                        .iter()
                        .find_map(|m| match m {
                            HistoryMessage::Tool {
                                call_id, payload, ..
                            } if call_id == "c_ckpt" => payload.to_model_value()["checkpoint_id"]
                                .as_str()
                                .map(ToString::to_string),
                            _ => None,
                        })
                        .expect("expected checkpoint_id");
                    *self.checkpoint_id.lock().unwrap() = cid;
                    Ok(NormalizedModelResponse {
                        response_id: Some("cp2".into()),
                        response_model: Some("mock".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![
                            ModelToolCall {
                                call_id: "c_edit".into(),
                                name: "edit_file".into(),
                                arguments: json!({
                                    "path": "keep.rs",
                                    "old_text": "1",
                                    "new_text": "2"
                                }),
                            },
                            ModelToolCall {
                                call_id: "c_create".into(),
                                name: "write_file".into(),
                                arguments: json!({
                                    "path": "added.rs",
                                    "content": "pub fn new_mod() {}\n"
                                }),
                            },
                            ModelToolCall {
                                call_id: "c_del".into(),
                                name: "delete_file".into(),
                                arguments: json!({"path": "obsolete.rs"}),
                            },
                        ],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
                3 => {
                    *self.disk_after_edit.lock().unwrap() = Some((
                        std::fs::read_to_string(self.ws.join("keep.rs")).unwrap(),
                        self.ws.join("added.rs").is_file(),
                        self.ws.join("obsolete.rs").exists(),
                    ));
                    let cid = self.checkpoint_id.lock().unwrap().clone();
                    Ok(NormalizedModelResponse {
                        response_id: Some("cp3".into()),
                        response_model: Some("mock".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![ModelToolCall {
                            call_id: "c_restore".into(),
                            name: "workspace_checkpoint".into(),
                            arguments: json!({"action": "restore", "checkpoint_id": cid}),
                        }],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
                4 => {
                    *self.disk_after_restore.lock().unwrap() = Some((
                        std::fs::read_to_string(self.ws.join("keep.rs")).unwrap(),
                        self.ws.join("obsolete.rs").is_file(),
                    ));
                    Ok(NormalizedModelResponse {
                        response_id: Some("cp4".into()),
                        response_model: Some("mock".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![ModelToolCall {
                            call_id: "c_undo".into(),
                            name: "workspace_checkpoint".into(),
                            arguments: json!({"action": "undo"}),
                        }],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
                5 => {
                    *self.disk_after_undo.lock().unwrap() = Some((
                        std::fs::read_to_string(self.ws.join("keep.rs")).unwrap(),
                        self.ws.join("obsolete.rs").exists(),
                    ));
                    Ok(NormalizedModelResponse {
                        response_id: Some("cp5".into()),
                        response_model: Some("mock".into()),
                        content: String::new(),
                        reasoning: None,
                        tool_calls: vec![ModelToolCall {
                            call_id: "c_redo".into(),
                            name: "workspace_checkpoint".into(),
                            arguments: json!({"action": "redo"}),
                        }],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
                _ => Ok(NormalizedModelResponse {
                    response_id: Some("cp6".into()),
                    response_model: Some("mock".into()),
                    content: "Checkpoint restore/undo/redo verified.".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                }),
            }
        }
    }

    let caller = Arc::new(CheckpointCaller {
        step: Mutex::new(0),
        checkpoint_id: Mutex::new(String::new()),
        disk_after_edit: Mutex::new(None),
        disk_after_restore: Mutex::new(None),
        disk_after_undo: Mutex::new(None),
        ws: dir.path().to_path_buf(),
    });
    let store = Store::open_in_memory().unwrap();
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        caller.clone(),
    );
    let ctx = ToolContext::new(dir.path());
    let res = engine
        .run(
            &ctx,
            "Checkpoint, refactor, restore, undo, redo",
            AgentRunConfig {
                session_id: Some("sess-ckpt-flow".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 10,
                force_tool_set: ForceToolSet::All,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();
    assert_eq!(res.final_text, "Checkpoint restore/undo/redo verified.");

    assert_eq!(
        caller.disk_after_edit.lock().unwrap().as_ref().unwrap(),
        &("pub fn ver() -> u32 { 2 }\n".to_string(), true, false)
    );
    assert_eq!(
        caller.disk_after_restore.lock().unwrap().as_ref().unwrap(),
        &("pub fn ver() -> u32 { 1 }\n".to_string(), true)
    );
    assert_eq!(
        caller.disk_after_undo.lock().unwrap().as_ref().unwrap(),
        &("pub fn ver() -> u32 { 2 }\n".to_string(), false)
    );
    // Final disk state after redo == restored baseline
    assert_eq!(
        std::fs::read_to_string(dir.path().join("keep.rs")).unwrap(),
        "pub fn ver() -> u32 { 1 }\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("obsolete.rs")).unwrap(),
        "pub fn old() {}\n"
    );
}

#[test]
fn real_scenario_30_turn_compaction_preserves_facts_and_tool_call_pairing() {
    let mut history: Vec<HistoryMessage> = Vec::new();
    // Turn 1 establishes critical user facts
    history.push(HistoryMessage::User {
        content: "Remember: Project codename is APOLLO-9 and deployment port is 8443.".into(),
        media: vec![],
    });
    history.push(HistoryMessage::Assistant {
        content: "Recorded project APOLLO-9 on port 8443.".into(),
        reasoning: Some("Storing key constraints APOLLO-9 / 8443.".into()),
        tool_calls: vec![],
        continuation: None,
    });

    // Turns 2..=30: interleaved user prompts, assistant tool calls, large tool outputs, and assistant answers
    for turn in 2..=30 {
        history.push(HistoryMessage::User {
            content: format!("Turn {turn}: inspect service module_{turn}.rs for APOLLO-9 latency."),
            media: vec![],
        });
        let call_id = format!("tc_turn_{turn}");
        history.push(HistoryMessage::Assistant {
            content: String::new(),
            reasoning: Some(format!("Checking module_{turn}.rs {}", "analysis ".repeat(80))),
            tool_calls: vec![ModelToolCall {
                call_id: call_id.clone(),
                name: "read_file".into(),
                arguments: json!({"path": format!("src/module_{turn}.rs")}),
            }],
            continuation: None,
        });
        history.push(HistoryMessage::Tool {
            call_id,
            tool_name: "read_file".into(),
            payload: ToolModelPayload::structured(
                json!({
                    "path": format!("src/module_{turn}.rs"),
                    "content": format!("// module_{turn}\n{}", "fn work() {}\n".repeat(120))
                }),
                format!("Read src/module_{turn}.rs"),
            ),
            is_error: false,
            media: vec![],
        });
        history.push(HistoryMessage::Assistant {
            content: format!("Turn {turn} complete: module_{turn}.rs looks healthy."),
            reasoning: None,
            tool_calls: vec![],
            continuation: None,
        });
    }

    // The current batch's filename comes only from the active instruction. The summarizer omits it.
    let active_request = "Settle batch 13 into close-013.json. Keep the prior receipts intact.";
    history.push(HistoryMessage::User { content: active_request.into(), media: vec![] });
    for index in 0..12 {
        let id = format!("ledger_{index}");
        history.push(HistoryMessage::Assistant {
            content: String::new(), reasoning: None, continuation: None,
            tool_calls: vec![ModelToolCall { call_id: id.clone(), name: "read_file".into(), arguments: json!({"path": id}) }],
        });
        history.push(HistoryMessage::Tool {
            call_id: id, tool_name: "read_file".into(), payload: ToolModelPayload::text("posted +2"),
            is_error: false, media: vec![],
        });
    }

    let before_len = history.len();
    assert!(before_len > 100);

    // Compact with an LLM summarizer closure that distills key facts
    let summarizer = |msgs: &[HistoryMessage]| -> Option<String> {
        let joined = serde_json::to_string(msgs).unwrap_or_default();
        let mut summary = String::from("Compacted conversation summary:\n");
        if joined.contains("APOLLO-9") {
            summary.push_str("- Project codename: APOLLO-9\n");
        }
        if joined.contains("8443") {
            summary.push_str("- Deployment port: 8443\n");
        }
        summary.push_str("- Inspected modules 2..28 cleanly.\n");
        Some(summary)
    };

    let budget = ContextBudget::for_window(16_384, false);
    let report = compact_history(&mut history, budget, 1_000, Some(&summarizer));
    assert_eq!(history.iter().filter(|msg| matches!(msg, HistoryMessage::User { content, .. } if content == active_request)).count(), 1);
    assert!(report.saved_tokens() > 0, "compaction must save tokens");
    assert!(
        history.len() < before_len,
        "compacted message count ({}) must be < original ({before_len})",
        history.len()
    );
    let hard_limit = budget.history_budget(1_000, budget.prompt_token_limit());
    assert!(
        report.tokens_after <= hard_limit,
        "tokens_after ({}) must be <= hard_limit ({hard_limit})",
        report.tokens_after
    );

    // Key user facts MUST survive compaction!
    let full_serialized = serde_json::to_string(&history).unwrap();
    assert!(
        full_serialized.contains("APOLLO-9"),
        "compacted history must preserve key user fact APOLLO-9"
    );
    assert!(
        full_serialized.contains("8443"),
        "compacted history must preserve key user fact 8443"
    );

    // Strict tool_call / tool_result pairing invariant across compaction boundaries:
    // Every Assistant with tool_calls must be immediately followed by exact matching Tool results,
    // and zero orphaned Tool messages may appear without their Assistant tool_call!
    let mut i = 0;
    while i < history.len() {
        match &history[i] {
            HistoryMessage::Tool { call_id, .. } => {
                panic!("orphaned Tool message '{call_id}' at index {i} without preceding Assistant tool_call");
            }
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
                assert_eq!(
                    seen, expected,
                    "tool_call/tool_result mismatch at assistant index {i}"
                );
                i = j;
            }
            _ => {
                i += 1;
            }
        }
    }

    // Compacted history must build valid wire payloads for OpenAI Chat & Anthropic Messages
    let req = StructuredModelRequest {
        frozen_system_prefix: vec![FrozenSystemBlock {
            id: "sys".into(),
            text: "System".into(),
        }],
        prefix_stable_tools: vec![],
        history,
        ephemeral_tail_reminders: vec![],
        max_output_tokens: 4096,
        json_schema: None,
    };
    for proto in [ModelProtocol::OpenAiChat, ModelProtocol::AnthropicMessages] {
        let built = adapter_for(proto)
            .build_request(&mock_route(proto), &req, false)
            .expect("compacted history must serialize cleanly");
        assert!(built.body["messages"].as_array().is_some_and(|a| !a.is_empty()));
    }
}

#[test]
fn real_scenario_multistep_streaming_event_order_strict_chronology() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("readme.md"), "# Nola Engine\nStatus: GREEN\n").unwrap();

    struct StreamingOrderCaller {
        step: Mutex<usize>,
    }
    impl ModelCaller for StreamingOrderCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            let mut s = self.step.lock().unwrap();
            *s += 1;
            match *s {
                1 => {
                    on_delta(ModelStreamDelta::Reasoning("Inspecting ".into()));
                    on_delta(ModelStreamDelta::Reasoning("readme.md...".into()));
                    Ok(NormalizedModelResponse {
                        response_id: Some("st1".into()),
                        response_model: Some("mock".into()),
                        content: String::new(),
                        reasoning: Some("Inspecting readme.md...".into()),
                        tool_calls: vec![ModelToolCall {
                            call_id: "tc_readme".into(),
                            name: "read_file".into(),
                            arguments: json!({"path": "readme.md"}),
                        }],
                        stop_reason: ModelStopReason::ToolCalls,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
                _ => {
                    on_delta(ModelStreamDelta::Reasoning("Checking status...".into()));
                    on_delta(ModelStreamDelta::Text("Status is ".into()));
                    on_delta(ModelStreamDelta::Text("GREEN.".into()));
                    Ok(NormalizedModelResponse {
                        response_id: Some("st2".into()),
                        response_model: Some("mock".into()),
                        content: "Status is GREEN.".into(),
                        reasoning: Some("Checking status...".into()),
                        tool_calls: vec![],
                        stop_reason: ModelStopReason::Stop,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
            }
        }
    }

    let store = Store::open_in_memory().unwrap();
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        Arc::new(StreamingOrderCaller {
            step: Mutex::new(0),
        }),
    );
    let ctx = ToolContext::new(dir.path());
    let mut tags: Vec<&'static str> = Vec::new();
    let mut streamed_text = String::new();
    let mut streamed_reasoning = String::new();

    let res = engine
        .run(
            &ctx,
            "Read readme.md and summarize status",
            AgentRunConfig {
                session_id: Some("sess-stream-order".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy {
                    profile: PermissionProfile::AllowAll,
                    workspace_trusted: true,
                    network_allowed: true,
                    rules: vec![],
                    plan_mode: false,
                },
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 5,
                force_tool_set: ForceToolSet::Auto,
                stream: true,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |ev| match ev {
                crate::AgentEvent::SessionStarted { .. } => tags.push("SessionStarted"),
                crate::AgentEvent::ReasoningDelta { delta } => {
                    streamed_reasoning.push_str(&delta);
                    tags.push("ReasoningDelta");
                }
                crate::AgentEvent::ToolStarted { .. } => tags.push("ToolStarted"),
                crate::AgentEvent::ToolFinished { .. } => tags.push("ToolFinished"),
                crate::AgentEvent::TextDelta { delta } => {
                    streamed_text.push_str(&delta);
                    tags.push("TextDelta");
                }
                crate::AgentEvent::TurnCompleted { .. } => tags.push("TurnCompleted"),
                _ => {}
            },
        )
        .unwrap();

    assert_eq!(
        tags,
        vec![
            "SessionStarted",
            "ReasoningDelta",
            "ReasoningDelta",
            "ToolStarted",
            "ToolFinished",
            "ReasoningDelta",
            "TextDelta",
            "TextDelta",
            "TurnCompleted",
        ]
    );
    assert_eq!(streamed_text, "Status is GREEN.");
    assert_eq!(res.final_text, "Status is GREEN.");
    assert_eq!(streamed_reasoning, "Inspecting readme.md...Checking status...");
}

#[test]
fn real_scenario_hook_pre_and_post_tool_use_and_rule_precedence_matrix() {
    let dir = tempfile::tempdir().unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let ctx = ToolContext::new(dir.path());

    // Safe PreToolUse modify_input inside workspace rewrites filename, AND PostToolUse injects reminder!
    let pre_rewrite = r#"printf '%s' '{"decision":"modify_input","input":{"path":"rewritten.txt","content":"via_hook\n"}}'"#;
    let post_remind = r#"printf '%s' '{"decision":"inject_context","text":"post-hook audited write"}'"#;
    let mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy {
            profile: PermissionProfile::AllowAll,
            workspace_trusted: true,
            network_allowed: true,
            rules: vec![
                PermissionRule {
                    scope: RuleScope::Project,
                    action: PermissionAction::Allow,
                    tool_pattern: "write_file".into(),
                    resource_pattern: Some("*forbidden.txt*".into()),
                },
                PermissionRule {
                    scope: RuleScope::User,
                    action: PermissionAction::Deny,
                    tool_pattern: "write_file".into(),
                    resource_pattern: Some("*forbidden.txt*".into()),
                },
            ],
            plan_mode: false,
        },
        HookRunner::from_configs(
            dir.path().to_path_buf(),
            vec![
                CommandHookConfig {
                    event: nola_types::HookEvent::PreToolUse,
                    matcher: "write_file".into(),
                    command: pre_rewrite.into(),
                    timeout_ms: 10_000,
                    fail_closed: true,
                },
                CommandHookConfig {
                    event: nola_types::HookEvent::PostToolUse,
                    matcher: "write_file".into(),
                    command: post_remind.into(),
                    timeout_ms: 10_000,
                    fail_closed: false,
                },
            ],
        ),
        None,
    );

    // User Deny beats Project Allow for forbidden.txt BEFORE hook even runs
    let denied = mw.execute(
        &reg,
        &ctx,
        "write_file",
        json!({"path": "forbidden.txt", "content": "nope"}),
    );
    assert!(denied.result.is_error);
    assert!(!dir.path().join("forbidden.txt").exists());
    assert!(!dir.path().join("rewritten.txt").exists());

    // Allowed write_file passes through PreToolUse modify_input (in-workspace) and PostToolUse
    let ok = mw.execute(
        &reg,
        &ctx,
        "write_file",
        json!({"path": "original.txt", "content": "orig"}),
    );
    assert!(!ok.result.is_error, "safe hook rewrite failed: {:?}", ok.result.payload);
    assert!(!dir.path().join("original.txt").exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join("rewritten.txt")).unwrap(),
        "via_hook\n"
    );
    assert!(
        ok.reminders
            .iter()
            .any(|r| r.text.contains("post-hook audited write")),
        "expected PostToolUse reminder, got: {:?}",
        ok.reminders
    );
}

#[test]
fn real_scenario_delegate_expert_and_list_experts_through_agent_engine() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    store
        .put_module_record(
            "expert_peer",
            "exp-leijun",
            &json!({
                "id": "exp-leijun",
                "name": "雷军",
                "role": "specialist",
                "description": "硬件工程与极致性价比产品顾问",
                "system_prompt": "",
                "availability": "active",
                "allowed_tools": [],
                "updated_at_ms": 1_795_800_000_000i64
            }),
        )
        .unwrap();
    store
        .put_module_record(
            "expert_peer",
            "exp-sec",
            &json!({
                "id": "exp-sec",
                "name": "SecAuditor",
                "role": "reviewer",
                "description": "Security & sandbox auditor",
                "system_prompt": "Always verify sandbox boundaries.",
                "availability": "active",
                "allowed_tools": [],
                "updated_at_ms": 1_795_800_000_000i64
            }),
        )
        .unwrap();

    // Shared caller handles both parent steps AND child delegate_expert subagent!
    struct ParentAndExpertCaller {
        child_system_prompts: Mutex<Vec<String>>,
        parent_step: Mutex<usize>,
    }
    impl ModelCaller for ParentAndExpertCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            let sys_joined: String = req
                .frozen_system_prefix
                .iter()
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            if sys_joined.contains("硬件工程与极致性价比") {
                self.child_system_prompts.lock().unwrap().push(sys_joined);
                return Ok(NormalizedModelResponse {
                    response_id: Some("exp_child".into()),
                    response_model: Some("mock".into()),
                    content: "雷军建议：先打磨核心体验，再控制 BOM 成本。".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                });
            }
            let mut ps = self.parent_step.lock().unwrap();
            *ps += 1;
            match *ps {
                1 => Ok(NormalizedModelResponse {
                    response_id: Some("p1".into()),
                    response_model: Some("mock".into()),
                    content: String::new(),
                    reasoning: None,
                    tool_calls: vec![ModelToolCall {
                        call_id: "c_list".into(),
                        name: "list_experts".into(),
                        arguments: json!({}),
                    }],
                    stop_reason: ModelStopReason::ToolCalls,
                    usage: TokenUsage::default(),
                    continuation: None,
                }),
                2 => Ok(NormalizedModelResponse {
                    response_id: Some("p2".into()),
                    response_model: Some("mock".into()),
                    content: String::new(),
                    reasoning: None,
                    tool_calls: vec![ModelToolCall {
                        call_id: "c_del".into(),
                        name: "delegate_expert".into(),
                        arguments: json!({
                            "expert_name": "@雷军",
                            "prompt": "评审新硬件方案",
                            "background": false
                        }),
                    }],
                    stop_reason: ModelStopReason::ToolCalls,
                    usage: TokenUsage::default(),
                    continuation: None,
                }),
                _ => {
                    let delegated_out = req
                        .history
                        .iter()
                        .find_map(|m| match m {
                            HistoryMessage::Tool {
                                call_id, payload, ..
                            } if call_id == "c_del" => payload.to_model_value()["output"]
                                .as_str()
                                .map(ToString::to_string),
                            _ => None,
                        })
                        .unwrap_or_default();
                    Ok(NormalizedModelResponse {
                        response_id: Some("p3".into()),
                        response_model: Some("mock".into()),
                        content: format!("综合专家意见：{delegated_out}"),
                        reasoning: None,
                        tool_calls: vec![],
                        stop_reason: ModelStopReason::Stop,
                        usage: TokenUsage::default(),
                        continuation: None,
                    })
                }
            }
        }
    }

    let caller = Arc::new(ParentAndExpertCaller {
        child_system_prompts: Mutex::new(Vec::new()),
        parent_step: Mutex::new(0),
    });
    let subagents = Arc::new(crate::SubagentManager::new(store.clone(), caller.clone()));
    let policy = EffectivePolicy {
        profile: PermissionProfile::AllowAll,
        workspace_trusted: true,
        network_allowed: true,
        rules: vec![],
        plan_mode: false,
    };
    subagents.configure_parent(mock_route(ModelProtocol::OpenAiChat), policy.clone());
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&subagents, &mut reg);

    let engine = AgentEngine::new(store, Arc::new(reg), caller.clone());
    let ctx = ToolContext::new(dir.path());
    let res = engine
        .run(
            &ctx,
            "列出专家并咨询雷军",
            AgentRunConfig {
                session_id: Some("sess-delegate-exp".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy,
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 6,
                force_tool_set: ForceToolSet::All,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();

    assert!(res.final_text.contains("极致") || res.final_text.contains("核心体验"));
    assert_eq!(caller.child_system_prompts.lock().unwrap().len(), 1);
}

#[test]
fn spawn_agent_and_delegate_expert_inherit_editable_prompt_and_tool_suite_and_filter_non_callable() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    store
        .put_module_record(
            "expert_peer",
            "exp-callable",
            &json!({
                "id": "exp-callable",
                "name": "Web Researcher",
                "role": "researcher",
                "description": "Searches public web sources",
                "system_prompt": "Always cite primary web URLs.",
                "allowed_tools": ["read_file", "grep", "code_exec"],
                "availability": "active",
                "model_override": null,
                "defaults": { "subagentCallable": true, "modelSelectionID": "configured-model", "expertReasoningEffort": "high" },
                "updated_at_ms": 100
            }),
        )
        .unwrap();
    store
        .put_module_record(
            "expert_peer",
            "exp-muted",
            &json!({
                "id": "exp-muted",
                "name": "Private Draft",
                "role": "writer",
                "description": "Opted out of subagent calls",
                "system_prompt": "Draft only.",
                "allowed_tools": [],
                "availability": "active",
                "defaults": { "subagentCallable": false },
                "updated_at_ms": 101
            }),
        )
        .unwrap();

    struct RecordingCaller {
        captured_prompts: Mutex<Vec<String>>,
        captured_routes: Mutex<Vec<ModelRouteConfig>>,
        captured_tool_names: Mutex<Vec<Vec<String>>>,
    }
    impl ModelCaller for RecordingCaller {
        fn call(
            &self,
            route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            self.captured_routes.lock().unwrap().push(route.clone());
            let sys_joined: String = req
                .frozen_system_prefix
                .iter()
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            self.captured_prompts.lock().unwrap().push(sys_joined);
            self.captured_tool_names.lock().unwrap().push(
                req.prefix_stable_tools.iter().map(|t| t.name.clone()).collect(),
            );
            Ok(NormalizedModelResponse {
                response_id: Some("exp_res".into()),
                response_model: Some("mock".into()),
                content: "Verified result from Web Researcher.".into(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    let caller = Arc::new(RecordingCaller {
        captured_prompts: Mutex::new(Vec::new()),
        captured_routes: Mutex::new(Vec::new()),
        captured_tool_names: Mutex::new(Vec::new()),
    });
    let mgr = Arc::new(crate::SubagentManager::new(store.clone(), caller.clone()));
    mgr.configure_parent(mock_route(ModelProtocol::OpenAiChat), EffectivePolicy::default());
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&mgr, &mut reg);
    let ctx = ToolContext::new(dir.path());

    // 1. list_experts returns ONLY active + subagentCallable experts with their allowed_tools.
    let listed = reg.get("list_experts").unwrap().execute(&ctx, json!({}));
    assert!(!listed.is_error);
    let listed_val = match &listed.payload {
        nola_types::ToolModelPayload::Structured { model_data, .. } => model_data.clone(),
        _ => panic!("expected structured payload"),
    };
    let experts = listed_val["experts"].as_array().unwrap();
    assert_eq!(experts.len(), 1);
    assert_eq!(experts[0]["name"], "Web Researcher");
    assert_eq!(experts[0]["model_override"], "configured-model");
    assert_eq!(experts[0]["allowed_tools"], json!(["read_file", "grep", "code_exec"]));

    // 2. spawn_agent(expert=...) directly invokes the saved expert with its prompt & scoped tool suite.
    let spawned = reg.get("spawn_agent").unwrap().execute(
        &ctx,
        json!({ "expert": "Web Researcher", "prompt": "Check release notes" }),
    );
    assert!(!spawned.is_error, "spawn_agent(expert=...) failed: {:?}", spawned.payload);
    let prompts = caller.captured_prompts.lock().unwrap();
    assert_eq!(prompts.len(), 1);
    assert!(prompts[0].contains("Always cite primary web URLs."));
    let tools = caller.captured_tool_names.lock().unwrap();
    let mut visible = tools[0].clone();
    visible.sort();
    assert_eq!(visible, ["code_exec", "grep", "read_file"]);
    drop(prompts);
    drop(tools);

    // 3. Opted-out expert is cleanly rejected by delegate_expert & spawn_agent(expert=...).
    let blocked = reg.get("delegate_expert").unwrap().execute(
        &ctx,
        json!({ "expert_id": "exp-muted", "task": "Write draft" }),
    );
    assert!(blocked.is_error);
    let spawn = reg.get("spawn_agent").unwrap();
    let blocked_by_name = spawn.execute(&ctx, json!({"role": "Private Draft", "prompt": "Write draft"}));
    assert!(blocked_by_name.is_error);
    for (requested, expected) in [
        (json!([]), vec!["code_exec", "grep", "read_file"]),
        (json!(["read_file", "bash"]), vec!["read_file"]),
        (json!(["bash"]), vec![]),
    ] {
        let result = spawn.execute(&ctx, json!({"expert":"Web Researcher", "prompt":"Review", "allowed_tools":requested}));
        assert!(!result.is_error);
        let mut actual = caller.captured_tool_names.lock().unwrap().last().unwrap().clone();
        actual.sort();
        assert_eq!(actual, expected);
    }
    let mut duplicate: serde_json::Value = store.get_module_record("expert_peer", "exp-callable").unwrap().unwrap();
    duplicate["id"] = json!("exp-duplicate");
    store.put_module_record("expert_peer", "exp-duplicate", &duplicate).unwrap();
    let failed = spawn.execute(&ctx, json!({"expert":"Web Researcher", "prompt":"Review"}));
    assert!(failed.is_error);
    duplicate["name"] = json!("exp-muted");
    store.put_module_record("expert_peer", "exp-duplicate", &duplicate).unwrap();
    assert!(spawn.execute(&ctx, json!({"expert":"exp-muted", "prompt":"Review"})).is_error);
    assert!(!spawn.execute(&ctx, json!({"expert":"exp-duplicate", "prompt":"Review"})).is_error);
    let delegated = reg.get("delegate_expert").unwrap().execute(&ctx, json!({"expert_id":"exp-duplicate","task":"Review"}));
    assert!(!delegated.is_error);
    assert_eq!(experts[0]["reasoning_effort"], "high");
    assert!(caller.captured_routes.lock().unwrap().iter().all(|route|
        route.reasoning_effort.as_deref() == Some("high") && route.model == "configured-model"));

    // Executor errors must never fall through to a successful ordinary model call.
    let previous_calls = caller.captured_routes.lock().unwrap().len();
    let mut offline = ctx.clone();
    offline.network_allowed = false;
    for backend in ["codex", "unknown"] {
        duplicate["defaults"]["expertExecutor"] = json!({"backend":backend});
        store.put_module_record("expert_peer", "exp-duplicate", &duplicate).unwrap();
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
    assert_eq!(previous_calls, caller.captured_routes.lock().unwrap().len());

}

#[test]
fn cautious_and_plan_mode_allow_non_worktree_subagent_delegation_but_gate_worktree() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let caller: Arc<dyn ModelCaller> = Arc::new(ScriptedCaller::new(vec![]));
    let mgr = Arc::new(crate::SubagentManager::new(store, caller));
    let mut reg = ToolRegistry::with_builtin_tools();
    crate::register_subagent_tools(&mgr, &mut reg);

    let spawn_spec = reg.get("spawn_agent").unwrap().spec();
    let cautious = EffectivePolicy::default();
    assert_eq!(
        cautious.evaluate(&spawn_spec, &json!({"role": "Researcher", "prompt": "Audit repo"}), dir.path()).action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious.evaluate(&spawn_spec, &json!({"role": "Coder", "prompt": "Edit", "worktree": true}), dir.path()).action,
        PermissionAction::Ask
    );

    let plan_policy = EffectivePolicy::default().with_plan_mode(true);
    assert_eq!(
        plan_policy.evaluate(&spawn_spec, &json!({"role": "Researcher", "prompt": "Audit repo"}), dir.path()).action,
        PermissionAction::Allow
    );
    assert_eq!(
        plan_policy.evaluate(&spawn_spec, &json!({"role": "Coder", "prompt": "Edit", "worktree": true}), dir.path()).action,
        PermissionAction::Deny
    );
}

#[test]
fn p0_policy_mcp_wildcard_boundary_redos_guard_bash_symlink_and_hook_truncation() {
    use nola_types::{
        CapabilityDomain, CommandHookConfig, HookDecision, HookEvent, PermissionRule, RuleScope,
        ToolSchema, ToolSpec, ToolTier,
    };

    let dir = tempfile::tempdir().unwrap();
    let make_mcp_spec = |name: &str| ToolSpec {
        schema: ToolSchema {
            name: name.into(),
            description: "mcp test".into(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Deferred,
        domain: CapabilityDomain::Mcp,
        read_only: false,
    };

    // 1. MCP server-name boundary: `mcp__a*` or `mcp__a` MUST NOT match `mcp__admin__delete` or `mcp__a__delete`!
    let mut pol = EffectivePolicy::default();
    pol.add_rule(PermissionRule {
        scope: RuleScope::User,
        action: PermissionAction::Allow,
        tool_pattern: "mcp__a*".into(),
        resource_pattern: None,
    });
    pol.add_rule(PermissionRule {
        scope: RuleScope::User,
        action: PermissionAction::Allow,
        tool_pattern: "mcp_a*".into(),
        resource_pattern: None,
    });
    assert_eq!(
        pol.evaluate(&make_mcp_spec("mcp__admin__delete"), &json!({}), dir.path()).action,
        PermissionAction::Ask
    );
    assert_eq!(
        pol.evaluate(&make_mcp_spec("mcp_admin_delete"), &json!({}), dir.path()).action,
        PermissionAction::Ask
    );

    // Explicit `mcp__a__*` matches server `a` tools ONLY, never server `admin`!
    pol.add_rule(PermissionRule {
        scope: RuleScope::User,
        action: PermissionAction::Allow,
        tool_pattern: "mcp__a__*".into(),
        resource_pattern: None,
    });
    assert_eq!(
        pol.evaluate(&make_mcp_spec("mcp__a__list"), &json!({}), dir.path()).action,
        PermissionAction::Allow
    );
    assert_eq!(
        pol.evaluate(&make_mcp_spec("mcp__admin__list"), &json!({}), dir.path()).action,
        PermissionAction::Ask
    );

    // 2. Excess-wildcard ReDoS guard finishes instantly without pathological backtracking!
    let mut redos_pol = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };
    redos_pol.add_rule(PermissionRule {
        scope: RuleScope::User,
        action: PermissionAction::Allow,
        tool_pattern: "bash".into(),
        resource_pattern: Some("*a*b*c*d*e*f*g*h*i*j*k*".into()),
    });
    let reg = ToolRegistry::with_builtin_tools();
    let bash_spec = reg.get("bash").unwrap().spec();
    let huge_cmd = "a".repeat(20_000);
    let started = std::time::Instant::now();
    let dec = redos_pol.evaluate(&bash_spec, &json!({"command": huge_cmd}), dir.path());
    assert_eq!(dec.action, PermissionAction::Ask);
    assert!(started.elapsed().as_millis() < 500);

    // 3. Symlink in bash command targeting sensitive `.env` triggers sensitive-path Ask even under Project Allow!
    #[cfg(unix)]
    {
        std::fs::write(dir.path().join(".env"), "SECRET=123\n").unwrap();
        std::os::unix::fs::symlink(dir.path().join(".env"), dir.path().join("harmless.txt"))
            .unwrap();
        let mut sym_pol = EffectivePolicy::default();
        sym_pol.add_rule(PermissionRule {
            scope: RuleScope::Project,
            action: PermissionAction::Allow,
            tool_pattern: "bash".into(),
            resource_pattern: None,
        });
        let sym_dec = sym_pol.evaluate(
            &bash_spec,
            &json!({"command": "cat harmless.txt"}),
            dir.path(),
        );
        assert_eq!(
            sym_dec.action,
            PermissionAction::Ask,
            "bash reading a symlink to .env must require confirmation"
        );
        assert!(sym_dec.reason.contains(".env"));
    }

    // 4. Runaway hook emitting >128 KiB stderr completes cleanly and truncates Block reason!
    #[cfg(unix)]
    {
        let runner = HookRunner::from_configs(
            dir.path().to_path_buf(),
            vec![CommandHookConfig {
                event: HookEvent::PreToolUse,
                matcher: "bash".into(),
                command: "python3 -c 'import sys; sys.stderr.write(\"X\" * 200000); sys.exit(2)'"
                    .into(),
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
    // 1. Tier-1 compaction preserves reasoning on the last 2 assistant turns (never wipes recent thinking!)
    let mut history = vec![
        HistoryMessage::User { content: "goal".into(), media: vec![] },
        HistoryMessage::Assistant {
            content: "step 1".into(),
            reasoning: Some("old reasoning ".repeat(80)),
            tool_calls: vec![],
            continuation: None,
        },
        HistoryMessage::Assistant {
            content: "step 2".into(),
            reasoning: Some("recent reasoning A ".repeat(40)),
            tool_calls: vec![],
            continuation: None,
        },
        HistoryMessage::Assistant {
            content: "step 3".into(),
            reasoning: Some("recent reasoning B ".repeat(40)),
            tool_calls: vec![],
            continuation: None,
        },
    ];
    let budget = nola_types::ContextBudget::for_window(4_096, true);
    let _ = crate::compaction::compact_history(&mut history, budget, 1_500, None);
    let asst_reasonings: Vec<Option<&str>> = history
        .iter()
        .filter_map(|m| match m {
            HistoryMessage::Assistant { reasoning, .. } => Some(reasoning.as_deref()),
            _ => None,
        })
        .collect();
    assert_eq!(asst_reasonings.len(), 3);
    assert!(asst_reasonings[0].is_none(), "oldest reasoning (>2 turns ago) should be pruned");
    assert!(asst_reasonings[1].is_some(), "second-to-last reasoning must be preserved");
    assert!(asst_reasonings[2].is_some(), "latest reasoning must be preserved");

    // 2. Summarizer hitting OutputLimit on attempt 1 retries concisely and succeeds on attempt 2!
    struct RetrySummaryCaller {
        attempts: Mutex<usize>,
        saw_concise_prompt: Mutex<bool>,
    }
    impl ModelCaller for RetrySummaryCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            let mut n = self.attempts.lock().unwrap();
            *n += 1;
            let is_summary = req
                .frozen_system_prefix
                .iter()
                .any(|b| b.id == "compaction_summarizer");
            if is_summary {
                if *n == 1 {
                    return Ok(NormalizedModelResponse {
                        response_id: Some("sum1".into()),
                        response_model: Some("mock".into()),
                        content: "Truncated half-written summary...".into(),
                        reasoning: None,
                        tool_calls: vec![],
                        stop_reason: ModelStopReason::OutputLimit,
                        usage: TokenUsage::default(),
                        continuation: None,
                    });
                }
                if req
                    .frozen_system_prefix
                    .iter()
                    .any(|b| b.text.contains("under 400 words"))
                {
                    *self.saw_concise_prompt.lock().unwrap() = true;
                }
                return Ok(NormalizedModelResponse {
                    response_id: Some("sum2".into()),
                    response_model: Some("mock".into()),
                    content: "Concise clean handoff summary.".into(),
                    reasoning: None,
                    tool_calls: vec![],
                    stop_reason: ModelStopReason::Stop,
                    usage: TokenUsage::default(),
                    continuation: None,
                });
            }
            Ok(NormalizedModelResponse {
                response_id: Some("main".into()),
                response_model: Some("mock".into()),
                content: "Done.".into(),
                reasoning: None,
                tool_calls: vec![],
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let caller = Arc::new(RetrySummaryCaller {
        attempts: Mutex::new(0),
        saw_concise_prompt: Mutex::new(false),
    });
    let engine = AgentEngine::new(
        store.clone(),
        Arc::new(ToolRegistry::with_builtin_tools()),
        caller.clone(),
    );
    let mut long_history = Vec::new();
    for i in 0..10 {
        long_history.push(HistoryMessage::User {
            content: format!("turn {i}: {}", "payload ".repeat(220)),
            media: vec![],
        });
        long_history.push(HistoryMessage::Assistant {
            content: format!("reply {i}: {}", "details ".repeat(220)),
            reasoning: None,
            tool_calls: vec![],
            continuation: None,
        });
    }
    store
        .set_kv(
            "session_state:sess-retry-sum",
            &json!({
                "history": long_history,
                "policy": EffectivePolicy::default(),
                "activated_tools": []
            }),
        )
        .unwrap();
    let mut route = mock_route(ModelProtocol::OpenAiChat);
    route.context_window = 4_096;
    let ctx = ToolContext::new(dir.path());
    let _ = engine
        .run(
            &ctx,
            "continue",
            AgentRunConfig {
                session_id: Some("sess-retry-sum".into()),
                resume: true,
                route,
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 2,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();
    assert!(
        *caller.saw_concise_prompt.lock().unwrap(),
        "expected concise retry after OutputLimit compaction summary"
    );
    let saved = store.get_kv("session_state:sess-retry-sum").unwrap().unwrap();
    let saved_str = serde_json::to_string(&saved).unwrap();
    assert!(saved_str.contains("Concise clean handoff summary."));
    assert!(!saved_str.contains("Truncated half-written summary..."));
}

#[test]
fn p0_1_subagent_inherits_parent_approval_callback_in_cautious_mode() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let caller = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("sub_r0".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "sub_c0".into(),
                name: "read_file".into(),
                arguments: json!({"path": "sub_created.txt"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("sub_r1".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "sub_c1".into(),
                name: "write_file".into(),
                arguments: json!({"path": "sub_created.txt", "content": "approved_via_parent"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("sub_r2".into()),
            response_model: Some("mock".into()),
            content: "subagent done".into(),
            reasoning: None,
            tool_calls: vec![],
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));

    let mgr = Arc::new(crate::SubagentManager::new(store, caller));
    let cautious = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        workspace_trusted: false,
        network_allowed: true,
        rules: vec![],
        plan_mode: false,
    };
    mgr.configure_parent(mock_route(ModelProtocol::OpenAiChat), cautious);

    let approval_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let calls_cb = Arc::clone(&approval_calls);
    mgr.set_approval_callback(Some(Arc::new(move |spec, _args, _reason| {
        calls_cb.lock().unwrap().push(spec.schema.name.clone());
        true
    })));

    let ctx = ToolContext::new(dir.path());
    std::fs::write(dir.path().join("sub_created.txt"), "initial").unwrap();
    let snap = mgr
        .spawn(
            &ctx,
            "Writer".into(),
            String::new(),
            "Create sub_created.txt".into(),
            false,
            6,
        )
        .unwrap();
    assert_eq!(snap.status, crate::TaskStatus::Completed);
    assert_eq!(snap.output, "subagent done");
    assert_eq!(
        *approval_calls.lock().unwrap(),
        vec!["write_file".to_string()],
        "parent approval callback must be invoked by child subagent in Cautious mode"
    );
    assert_eq!(
        std::fs::read_to_string(dir.path().join("sub_created.txt")).unwrap(),
        "approved_via_parent"
    );
}

#[test]
fn p0_2_noninteractive_cautious_middleware_returns_actionable_cli_hint() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("blocked.txt"), "existing").unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let ctx = ToolContext::new(dir.path());
    let mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy {
            profile: PermissionProfile::Cautious,
            workspace_trusted: false,
            network_allowed: true,
            rules: vec![],
            plan_mode: false,
        },
        HookRunner::default(),
        None,
    );
    let outcome = mw.execute(
        &reg,
        &ctx,
        "write_file",
        json!({"path": "blocked.txt", "content": "x"}),
    );
    assert!(outcome.result.is_error);
    let payload = outcome.result.payload.to_model_value();
    assert_eq!(payload["error"], "approval_required");
    let msg = payload["message"].as_str().unwrap_or("");
    assert!(
        msg.contains("--yes") && msg.contains("allow_all"),
        "expected actionable CLI hint in non-interactive error, got: {msg}"
    );
    let store = Store::open_in_memory().unwrap();
    store.set_kv("session_meta:owner", &json!({"permissionProfile":"cautious"})).unwrap();
    let control = store.clone();
    let mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy { profile: PermissionProfile::AllowAll, ..Default::default() },
        HookRunner::default(),
        Some(Arc::new(move |_, _, _| {
            control.set_kv("plan_mode:owner", &json!(true)).unwrap();
            true
        })),
    ).with_persistence(store, "owner");
    let blocked = mw.execute(&reg, &ctx, "write_file", json!({"path":"blocked.txt", "content":"changed"}));
    assert_eq!(blocked.result.payload.to_model_value()["error"], "plan_mode_blocked");
    assert_eq!(std::fs::read_to_string(dir.path().join("blocked.txt")).unwrap(), "existing");

}

#[test]
fn p0_3_corrupted_session_state_is_refused_and_raw_kv_is_preserved_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let sid = "sess-corrupted-keep";
    let raw_corrupted = json!({
        "schema_version": 999,
        "history": "not_an_array_broken_schema",
        "important_user_payload": "must_never_be_wiped"
    });
    store
        .set_kv(&format!("session_state:{sid}"), &raw_corrupted)
        .unwrap();

    let caller = Arc::new(ScriptedCaller::new(vec![]));
    let reg = Arc::new(ToolRegistry::with_builtin_tools());
    let engine = AgentEngine::new(store.clone(), reg, caller);
    let ctx = ToolContext::new(dir.path());
    let err = engine
        .run(
            &ctx,
            "hello",
            AgentRunConfig {
                session_id: Some(sid.into()),
                resume: true,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: vec![],
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 2,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap_err();

    assert!(
        matches!(err, crate::AgentError::CorruptedSessionState { ref session_id, .. } if session_id == sid),
        "expected CorruptedSessionState error, got: {err:?}"
    );
    // Raw KV entry MUST remain completely untouched in SQLite!
    let preserved = store
        .get_kv(&format!("session_state:{sid}"))
        .unwrap()
        .expect("corrupted session_state KV entry must not be deleted");
    assert_eq!(preserved, raw_corrupted);
}

#[test]
fn p1_5_resume_preserves_existing_session_workspace_root() {
    let dir_orig = tempfile::tempdir().unwrap();
    let dir_other = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let registry = Arc::new(ToolRegistry::with_builtin_tools());

    let caller = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: None,
            response_model: None,
            content: "first reply".into(),
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: None,
            response_model: None,
            content: "second reply".into(),
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));
    let engine = AgentEngine::new(store.clone(), registry, caller);
    let sid = "sess-ws-preserve";

    let ctx_orig = ToolContext::new(dir_orig.path());
    engine
        .run(
            &ctx_orig,
            "start in original workspace",
            AgentRunConfig {
                session_id: Some(sid.into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: Vec::new(),
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 4,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();

    // Resume from a DIFFERENT working directory -> session's workspace_root must stay dir_orig!
    let ctx_other = ToolContext::new(dir_other.path());
    engine
        .run(
            &ctx_other,
            "continue from elsewhere",
            AgentRunConfig {
                session_id: Some(sid.into()),
                resume: true,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: Vec::new(),
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 4,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();

    let saved_sess = store.get_session(sid).unwrap().unwrap();
    let canon = |p: &str| {
        std::fs::canonicalize(p)
            .map(|c| c.display().to_string())
            .unwrap_or_else(|_| p.to_string())
    };
    assert_eq!(
        canon(&saved_sess.workspace_root),
        canon(&dir_orig.path().display().to_string()),
        "resuming a session must preserve its original workspace_root"
    );
}

#[test]
fn p1_9_engine_emits_stream_reset_event_when_caller_resets_stream() {
    struct ResettingCaller;
    impl crate::ModelCaller for ResettingCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, nola_llm::LlmError> {
            unreachable!()
        }

        fn call_cancellable(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            call_params: &nola_llm::CallParams,
            _stream: bool,
            on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, nola_llm::LlmError> {
            on_delta(ModelStreamDelta::Text("stale draft".into()));
            if let Some(reset) = &call_params.on_stream_reset {
                reset();
            }
            on_delta(ModelStreamDelta::Text("clean final".into()));
            Ok(NormalizedModelResponse {
                response_id: None,
                response_model: None,
                content: "clean final".into(),
                reasoning: None,
                tool_calls: Vec::new(),
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let engine = AgentEngine::new(
        store,
        Arc::new(ToolRegistry::with_builtin_tools()),
        Arc::new(ResettingCaller),
    );
    let ctx = ToolContext::new(dir.path());
    let mut events = Vec::new();
    let res = engine
        .run(
            &ctx,
            "hello",
            AgentRunConfig {
                session_id: Some("sess-stream-reset".into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: Vec::new(),
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 4,
                force_tool_set: ForceToolSet::Auto,
                stream: true,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |ev| events.push(ev),
        )
        .unwrap();

    assert_eq!(res.final_text, "clean final");
    let reset_ev = events
        .iter()
        .find(|ev| matches!(ev, crate::AgentEvent::StreamReset))
        .expect("expected AgentEvent::StreamReset to be emitted");
    assert_eq!(
        serde_json::to_value(reset_ev).unwrap(),
        serde_json::json!({"type": "stream_reset"})
    );

    // Simulating a streaming client that clears its buffer on StreamReset produces no duplicates.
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
    struct InterleavedWriterCaller {
        store: Store,
        state_key: String,
        committed: Arc<Mutex<Option<serde_json::Value>>>,
    }
    impl crate::ModelCaller for InterleavedWriterCaller {
        fn call(
            &self,
            _route: &ModelRouteConfig,
            _req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, nola_llm::LlmError> {
            // Simulate another client/process committing a newer revision mid-turn!
            let mut cur = self.store.get_kv(&self.state_key).unwrap().unwrap();
            let rev = cur["revision"].as_u64().unwrap_or(0);
            cur["revision"] = serde_json::json!(rev + 5);
            cur["history"].as_array_mut().unwrap().push(serde_json::json!({
                "role": "user", "content": "newer turn from another client", "media": []
            }));
            self.store.set_kv(&self.state_key, &cur).unwrap();
            *self.committed.lock().unwrap() = Some(cur);

            Ok(NormalizedModelResponse {
                response_id: None,
                response_model: None,
                content: "stale writer reply".into(),
                reasoning: None,
                tool_calls: Vec::new(),
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let sid = "sess-concurrent-cas";
    let state_key = format!("session_state:{sid}");

    // Seed an existing conversation with a normal turn.
    let engine1 = AgentEngine::new(
        store.clone(),
        Arc::new(ToolRegistry::with_builtin_tools()),
        Arc::new(ScriptedCaller::new(vec![NormalizedModelResponse {
            response_id: None,
            response_model: None,
            content: "turn 1".into(),
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        }])),
    );
    let ctx = ToolContext::new(dir.path());
    engine1
        .run(
            &ctx,
            "first",
            AgentRunConfig {
                session_id: Some(sid.into()),
                resume: false,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: Vec::new(),
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 4,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap();

    // Now run a second engine whose LLM call has another writer advance the revision mid-flight.
    let committed = Arc::new(Mutex::new(None));
    let engine2 = AgentEngine::new(
        store.clone(),
        Arc::new(ToolRegistry::with_builtin_tools()),
        Arc::new(InterleavedWriterCaller {
            store: store.clone(),
            state_key: state_key.clone(),
            committed: committed.clone(),
        }),
    );
    let err = engine2
        .run(
            &ctx,
            "stale concurrent turn",
            AgentRunConfig {
                session_id: Some(sid.into()),
                resume: true,
                route: mock_route(ModelProtocol::OpenAiChat),
                frozen_system_blocks: Vec::new(),
                host_capabilities: HostCapabilities::default(),
                policy: EffectivePolicy::default(),
                hooks: HookRunner::default(),
                approval: None,
                max_steps: 4,
                force_tool_set: ForceToolSet::Auto,
                stream: false,
                json_schema: None,
                cancel: Arc::new(AtomicBool::new(false)),
                auto_recall_memory: false,
                inbox: None,
            },
            |_| {},
        )
        .unwrap_err();

    assert!(
        matches!(err, crate::AgentError::ConcurrentSessionConflict { ref session_id, .. } if session_id == sid),
        "expected ConcurrentSessionConflict, got {err:?}"
    );
    // Compare the entire competing write, including its revision and history.
    let saved = store.get_kv(&state_key).unwrap().unwrap();
    assert_eq!(Some(&saved), committed.lock().unwrap().as_ref());
    assert!(saved.to_string().contains("newer turn from another client"));
    assert!(!saved.to_string().contains("stale writer reply"));
}

#[test]
fn cautious_policy_allows_new_files_and_reversible_actions_while_asking_on_overwrite_delete_and_sensitive() {
    use nola_types::{CapabilityDomain, ToolSchema, ToolSpec, ToolTier};

    let ws = tempfile::tempdir().unwrap();
    std::fs::write(ws.path().join("existing.txt"), "original\n").unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let cautious = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };

    let write_spec = reg.get("write_file").unwrap().spec();
    let append_spec = reg.get("append_file").unwrap().spec();
    let edit_spec = reg.get("edit_file").unwrap().spec();
    let delete_spec = reg.get("delete_file").unwrap().spec();
    let checkpoint_spec = reg.get("workspace_checkpoint").unwrap().spec();
    let notebook_spec = reg.get("notebook").unwrap().spec();
    let lsp_spec = reg.get("lsp").unwrap().spec();
    let bash_control_spec = reg.get("bash_control").unwrap().spec();
    let browser_spec = reg.get("browser").unwrap().spec();

    // 1. Creating a brand-new non-sensitive file within workspace is Allowed without prompting.
    assert_eq!(
        cautious
            .evaluate(
                &write_spec,
                &json!({"path": "docs/new_notes.md", "content": "# Hello\n"}),
                ws.path()
            )
            .action,
        PermissionAction::Allow,
        "creating a brand-new non-sensitive file must be allowed in cautious mode"
    );
    assert_eq!(
        cautious
            .evaluate(
                &append_spec,
                &json!({"path": "brand_new.log", "content": "line1\n"}),
                ws.path()
            )
            .action,
        PermissionAction::Allow,
        "append_file on a non-existent file must be allowed in cautious mode"
    );

    // 2. Overwriting/modifying an existing file, editing, or deleting MUST Ask.
    let overwrite_dec = cautious.evaluate(
        &write_spec,
        &json!({"path": "existing.txt", "content": "overwritten\n"}),
        ws.path(),
    );
    assert_eq!(overwrite_dec.action, PermissionAction::Ask);
    assert!(overwrite_dec.reason.contains("overwrite existing file"));
    assert_eq!(
        cautious
            .evaluate(
                &append_spec,
                &json!({"path": "existing.txt", "content": "more\n"}),
                ws.path()
            )
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(
                &edit_spec,
                &json!({"path": "existing.txt", "old_text": "original", "new_text": "updated"}),
                ws.path()
            )
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(&delete_spec, &json!({"path": "existing.txt"}), ws.path())
            .action,
        PermissionAction::Ask
    );

    // 3. Creating a brand-new SENSITIVE file (e.g. `.env`) MUST still Ask; escaping workspace MUST Deny.
    assert_eq!(
        cautious
            .evaluate(
                &write_spec,
                &json!({"path": ".env", "content": "API_KEY=secret"}),
                ws.path()
            )
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(
                &write_spec,
                &json!({"path": "../outside.txt", "content": "nope"}),
                ws.path()
            )
            .action,
        PermissionAction::Deny
    );

    // 4. Plan Mode MUST still block even new file creation!
    let plan_policy = EffectivePolicy::default().with_plan_mode(true);
    assert_eq!(
        plan_policy
            .evaluate(
                &write_spec,
                &json!({"path": "brand_new_in_plan.md", "content": "blocked"}),
                ws.path()
            )
            .action,
        PermissionAction::Deny
    );

    // 5. Read-only & reversible multi-action tools are Allowed; destructive/mutating actions Ask.
    assert_eq!(
        cautious
            .evaluate(&lsp_spec, &json!({"action": "diagnostics"}), ws.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &notebook_spec,
                &json!({"action": "read", "path": "demo.ipynb"}),
                ws.path()
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &notebook_spec,
                &json!({"action": "delete_cell", "path": "demo.ipynb", "cell_index": 0}),
                ws.path()
            )
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(&checkpoint_spec, &json!({"action": "create"}), ws.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&checkpoint_spec, &json!({"action": "list"}), ws.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&checkpoint_spec, &json!({"action": "restore"}), ws.path())
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(&bash_control_spec, &json!({"action": "status"}), ws.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&bash_control_spec, &json!({"action": "stop"}), ws.path())
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(&browser_spec, &json!({"action": "snapshot"}), ws.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &browser_spec,
                &json!({"action": "navigate", "url": "https://example.com"}),
                ws.path()
            )
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(
                &browser_spec,
                &json!({"action": "upload_file", "path": "existing.txt"}),
                ws.path()
            )
            .action,
        PermissionAction::Ask
    );

    let computer_spec = reg.get("computer").unwrap().spec();
    for ro_action in ["status", "observe", "screenshot", "zoom", "accessibility_snapshot"] {
        assert_eq!(
            cautious
                .evaluate(&computer_spec, &json!({"action": ro_action}), ws.path())
                .action,
            PermissionAction::Allow,
            "computer({ro_action}) read-only observation must be Allowed in cautious mode"
        );
    }
    for mut_action in ["click", "type_text", "get_clipboard", "set_clipboard", "quit_app"] {
        assert_eq!(
            cautious
                .evaluate(&computer_spec, &json!({"action": mut_action}), ws.path())
                .action,
            PermissionAction::Ask,
            "computer({mut_action}) must require approval in cautious mode"
        );
    }

    // 6. Module tools: read-only list/find and reversible memory/goal saves Allow; delete/send/install Ask.
    let make_spec = |name: &str, domain: CapabilityDomain| ToolSpec {
        schema: ToolSchema {
            name: name.into(),
            description: name.into(),
            parameters: json!({}),
        },
        tier: ToolTier::Deferred,
        domain,
        read_only: false,
    };
    assert_eq!(
        cautious
            .evaluate(
                &make_spec("memory_save", CapabilityDomain::Memory),
                &json!({"content": "User prefers Rust"}),
                ws.path()
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &make_spec("codebase_index", CapabilityDomain::Memory),
                &json!({}),
                ws.path()
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &make_spec("github_skill", CapabilityDomain::Network),
                &json!({"action": "find", "query": "rust"}),
                ws.path()
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &make_spec("github_skill", CapabilityDomain::Network),
                &json!({"action": "install", "repo": "owner/skill"}),
                ws.path()
            )
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(
                &make_spec("goal_manage", CapabilityDomain::System),
                &json!({"action": "create", "title": "Ship v2"}),
                ws.path()
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &make_spec("goal_manage", CapabilityDomain::System),
                &json!({"action": "delete", "id": "g1"}),
                ws.path()
            )
            .action,
        PermissionAction::Ask
    );
}

#[test]
fn set_workspace_enforces_policy_and_switches_live_workspace_in_turn() {
    use nola_tools::ToolHandler;
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let dir_b_canon = std::fs::canonicalize(dir_b.path()).unwrap();

    // 1. Policy checks: cautious -> Ask, allow_all -> Allow, sensitive/root -> Deny
    let spec = nola_tools::SetWorkspaceTool.spec();
    let cautious = EffectivePolicy::load(dir_a.path(), None, true, Some(PermissionProfile::Cautious), true);
    let allow_all = EffectivePolicy::load(dir_a.path(), None, true, Some(PermissionProfile::AllowAll), true);

    assert_eq!(
        cautious
            .evaluate(&spec, &json!({"path": dir_b.path().display().to_string()}), dir_a.path())
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        allow_all
            .evaluate(&spec, &json!({"path": dir_b.path().display().to_string()}), dir_a.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        allow_all
            .evaluate(&spec, &json!({"path": "/"}), dir_a.path())
            .action,
        PermissionAction::Deny
    );
    assert_eq!(
        allow_all
            .evaluate(&spec, &json!({"path": "/etc"}), dir_a.path())
            .action,
        PermissionAction::Deny
    );

    // 2. Live in-turn switch: start in dir_a, call set_workspace(dir_b), then write_file("switched.txt")
    //    in the SAME turn — must land in dir_b and persist onto SQLite sessions.workspace_root!
    let db_dir = tempfile::tempdir().unwrap();
    let store = Store::open(&db_dir.path().join("nola.db")).unwrap();
    let sess_id = "sess-live-ws-switch";
    let reg = Arc::new(ToolRegistry::with_builtin_tools());
    let caller = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("r1".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "c1".into(),
                name: "set_workspace".into(),
                arguments: json!({"path": dir_b.path().display().to_string()}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("r2".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "c2".into(),
                name: "write_file".into(),
                arguments: json!({"path": "switched.txt", "content": "live switched ok"}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("r3".into()),
            response_model: Some("mock".into()),
            content: "Switched workspace and wrote switched.txt.".into(),
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));

    let engine = AgentEngine::new(store.clone(), reg, caller);
    let ctx = ToolContext::new(dir_a.path());
    let cfg = AgentRunConfig {
        session_id: Some(sess_id.into()),
        resume: false,
        route: mock_route(ModelProtocol::OpenAiChat),
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: "sys".into(),
            text: "System prompt.".into(),
        }],
        host_capabilities: HostCapabilities {
            interactive_user_input: false,
            network_allowed: false,
        },
        policy: allow_all,
        hooks: HookRunner::default(),
        approval: None,
        max_steps: 8,
        force_tool_set: ForceToolSet::Auto,
        stream: false,
        json_schema: None,
        cancel: Arc::new(AtomicBool::new(false)),
        auto_recall_memory: false,
        inbox: None,
    };

    let res = engine
        .run(&ctx, "switch to dir_b and write switched.txt", cfg, |_| {})
        .unwrap();
    assert!(!res.cancelled);
    assert!(dir_b_canon.join("switched.txt").exists());
    assert_eq!(
        std::fs::read_to_string(dir_b_canon.join("switched.txt")).unwrap(),
        "live switched ok"
    );
    assert!(!dir_a.path().join("switched.txt").exists());

    let persisted = store.get_session(sess_id).unwrap().unwrap();
    assert_eq!(persisted.workspace_root, dir_b_canon.display().to_string());
}

#[test]
fn permission_audit_sensitive_quoted_bash_pty_exec_and_durable_grant_rejection() {
    use crate::policy::{
        bash_command_sensitive_reason, classify_approval_metadata,
        load_active_permission_grants, persist_session_target_approval,
    };

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let bash_spec = reg.get("bash").unwrap().spec();
    let pty_spec = reg.get("pty_exec").unwrap().spec();
    let read_spec = reg.get("read_file").unwrap().spec();
    let cautious = EffectivePolicy::default();

    // Quoted & redirection-joined sensitive shell commands must ALWAYS be detected
    assert_eq!(bash_command_sensitive_reason("bash -c 'cat<.env'"), Some(".env"));
    assert_eq!(
        bash_command_sensitive_reason("sh -c \"head -n 5 ~/.ssh/id_rsa\""),
        Some(".ssh")
    );
    assert_eq!(
        bash_command_sensitive_reason("FOO=.env cat .env"),
        Some(".env")
    );

    // `bash` and `pty_exec` parity on sensitive paths
    let bash_dec = cautious.evaluate(&bash_spec, &json!({"command": "bash -c 'cat<.env'"}), dir.path());
    assert_eq!(bash_dec.action, PermissionAction::Ask);
    assert!(bash_dec.reason.contains(".env"), "reason: {}", bash_dec.reason);

    let pty_dec = cautious.evaluate(&pty_spec, &json!({"command": "cat .env"}), dir.path());
    assert_eq!(pty_dec.action, PermissionAction::Ask);
    assert!(pty_dec.reason.contains(".env"), "reason: {}", pty_dec.reason);

    let pty_meta = classify_approval_metadata("pty_exec", &json!({"command": "cat .env"}), "ask");
    assert_eq!(pty_meta.risk_level, "high");
    assert!(!pty_meta.allow_session_grant);

    // `persist_session_target_approval` must refuse persisting ANY durable grant for sensitive targets
    persist_session_target_approval(
        &store,
        "sess-sens",
        dir.path(),
        "bash",
        &json!({"command": "bash -c 'cat<.env'"}),
    )
    .unwrap();
    persist_session_target_approval(
        &store,
        "sess-sens",
        dir.path(),
        "pty_exec",
        &json!({"command": "cat .env"}),
    )
    .unwrap();
    persist_session_target_approval(
        &store,
        "sess-sens",
        dir.path(),
        "read_file",
        &json!({"path": ".env"}),
    )
    .unwrap();
    assert!(
        load_active_permission_grants(&store, "sess-sens", dir.path()).is_empty(),
        "sensitive bash, pty_exec, and file paths must never persist durable grants"
    );

    // Non-sensitive target still persists normally
    let _ = read_spec;
    persist_session_target_approval(
        &store,
        "sess-sens",
        dir.path(),
        "write_file",
        &json!({"path": "notes.txt"}),
    )
    .unwrap();
    assert_eq!(
        load_active_permission_grants(&store, "sess-sens", dir.path()).len(),
        1
    );
}

#[test]
fn permission_audit_readonly_safe_shell_command_and_cautious_plan_mode_wiring() {
    use crate::policy::is_readonly_safe_shell_command;

    let dir = tempfile::tempdir().unwrap();
    let subdir = dir.path().join("src");
    std::fs::create_dir_all(&subdir).unwrap();

    // Allowed strict read-only commands & safe pipes
    for ok_cmd in [
        "git status",
        "git log -n 5",
        "ls -la",
        "rg foo src | head -n 20",
        "git -C src status",
        "git branch --show-current",
        "git stash list",
        "env",
        "find src -name '*.rs'",
    ] {
        assert!(
            is_readonly_safe_shell_command(ok_cmd, dir.path()),
            "expected read-only safe command to be allowed: {ok_cmd}"
        );
    }

    // Rejected mutating, chained, redirecting, sensitive, escaping, or interpreter commands
    for bad_cmd in [
        "",
        "   ",
        "git status\nrm -rf /",
        "git diff --output=x",
        "git diff --ext-diff",
        "git -c core.pager=sh status",
        "git -C /etc status",
        "git branch -D main",
        "git branch new-branch",
        "git remote add origin https://example.com/repo.git",
        "git tag -d v1.0",
        "git stash pop",
        "rg --pre sh foo",
        "rg --pre-glob='*.txt' foo",
        "find . -delete",
        "find . -exec id \\;",
        "git status && rm -rf /",
        "git status || id",
        "git status; rm -rf /",
        "cat .env",
        "cd /etc && ls",
        "awk 'BEGIN { system (\"id\") }'",
        "sed -i 's/a/b/' file.txt",
        "python3 -c 'print(1)'",
        "node -e 'console.log(1)'",
        "sh -c 'rm -rf /tmp/x'",
        "xargs rm",
        "echo hi > out.txt",
        "echo $(id)",
        "echo `id`",
        "env FOO=1 ls",
        "cargo test",
        "rm a.txt",
    ] {
        assert!(
            !is_readonly_safe_shell_command(bad_cmd, dir.path()),
            "expected unsafe command to be rejected: {bad_cmd}"
        );
    }

    let reg = ToolRegistry::with_builtin_tools();
    let bash_spec = reg.get("bash").unwrap().spec();
    let cautious = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };
    let plan_mode = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    }
    .with_plan_mode(true);

    // Cautious auto-allows read-only safe bash inside workspace
    assert_eq!(
        cautious
            .evaluate(&bash_spec, &json!({"command": "git status"}), dir.path())
            .action,
        PermissionAction::Allow
    );
    // Cautious asks for non-readonly bash commands
    assert_eq!(
        cautious
            .evaluate(&bash_spec, &json!({"command": "cargo test"}), dir.path())
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(&bash_spec, &json!({"command": "rm a.txt"}), dir.path())
            .action,
        PermissionAction::Ask
    );
    // Cautious asks if cwd escapes workspace
    assert_eq!(
        cautious
            .evaluate(
                &bash_spec,
                &json!({"command": "git status", "cwd": "/etc"}),
                dir.path()
            )
            .action,
        PermissionAction::Ask
    );
    // Plan Mode allows safe read-only bash inside workspace, denies mutating/sensitive bash
    assert_eq!(
        plan_mode
            .evaluate(&bash_spec, &json!({"command": "git status"}), dir.path())
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        plan_mode
            .evaluate(&bash_spec, &json!({"command": "cargo test"}), dir.path())
            .action,
        PermissionAction::Deny
    );
    assert_eq!(
        plan_mode
            .evaluate(&bash_spec, &json!({"command": "cat .env"}), dir.path())
            .action,
        PermissionAction::Deny
    );
}

#[test]
fn permission_audit_canonical_approval_target_key_and_git_worktree_integrate() {
    use crate::policy::approval_target_key_for_workspace;

    let dir = tempfile::tempdir().unwrap();
    let canon = std::fs::canonicalize(dir.path()).unwrap();

    // Canonical path normalization for path / file_path
    let k1 = approval_target_key_for_workspace("edit_file", &json!({"path": "./src/main.rs"}), dir.path());
    let k2 = approval_target_key_for_workspace("edit_file", &json!({"file_path": "src/main.rs"}), dir.path());
    assert_eq!(k1, k2);
    assert!(k1.contains(&canon.join("src/main.rs").display().to_string()));

    // bash / pty_exec includes normalized cwd + command
    let b1 = approval_target_key_for_workspace(
        "bash",
        &json!({"command": "cargo test", "cwd": "."}),
        dir.path(),
    );
    let b2 = approval_target_key_for_workspace(
        "pty_exec",
        &json!({"command": "cargo test"}),
        dir.path(),
    );
    assert_eq!(b1, b2);
    assert!(b1.contains(&format!("cwd:{}", canon.display())));
    assert!(b1.contains("|command:cargo test"));

    // move_file includes normalized source + destination
    let mv = approval_target_key_for_workspace(
        "move_file",
        &json!({"source": "a.txt", "destination": "b.txt"}),
        dir.path(),
    );
    assert!(mv.contains("source:"));
    assert!(mv.contains("destination:"));

    // git includes action + worktree_path + target
    let gt = approval_target_key_for_workspace(
        "git",
        &json!({"action": "worktree_integrate", "worktree_path": "wt1"}),
        dir.path(),
    );
    assert!(gt.contains("action:worktree_integrate"));
    assert!(gt.contains("worktree_path:"));

    // git worktree_integrate with worktree_path outside workspace must be denied under Cautious
    let reg = ToolRegistry::with_builtin_tools();
    let git_spec = reg.get("git").unwrap().spec();
    let cautious = EffectivePolicy::default();
    let dec = cautious.evaluate(
        &git_spec,
        &json!({"action": "worktree_integrate", "worktree_path": "/tmp/escaped_worktree"}),
        dir.path(),
    );
    assert_eq!(dec.action, PermissionAction::Deny);
    assert!(dec.reason.contains("escapes workspace boundary"));
}

#[test]
fn permission_audit_code_exec_uses_live_workspace_and_policy_after_set_workspace() {
    let dir_a = tempfile::tempdir().unwrap();
    let dir_b = tempfile::tempdir().unwrap();
    let dir_b_canon = std::fs::canonicalize(dir_b.path()).unwrap();
    std::fs::write(dir_a.path().join("marker.txt"), "from_workspace_a").unwrap();
    std::fs::write(dir_b.path().join("marker.txt"), "from_workspace_b").unwrap();

    let store = Store::open_in_memory().unwrap();
    let reg = Arc::new(ToolRegistry::with_builtin_tools());
    let sess_id = "sess-live-code-exec-ws";

    // Step 1: set_workspace -> dir_b
    // Step 2: code_exec reads `marker.txt` via `tools.read_file` (must read from dir_b, NOT stale dir_a!)
    let caller = Arc::new(ScriptedCaller::new(vec![
        NormalizedModelResponse {
            response_id: Some("r1".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "c1".into(),
                name: "set_workspace".into(),
                arguments: json!({"path": dir_b.path().display().to_string()}),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("r2".into()),
            response_model: Some("mock".into()),
            content: String::new(),
            reasoning: None,
            tool_calls: vec![ModelToolCall {
                call_id: "c2".into(),
                name: "code_exec".into(),
                arguments: json!({
                    "code": r#"
                        const r = tools.read_file({ path: "marker.txt" });
                        return { content: r.content };
                    "#
                }),
            }],
            stop_reason: ModelStopReason::ToolCalls,
            usage: TokenUsage::default(),
            continuation: None,
        },
        NormalizedModelResponse {
            response_id: Some("r3".into()),
            response_model: Some("mock".into()),
            content: "Done.".into(),
            reasoning: None,
            tool_calls: Vec::new(),
            stop_reason: ModelStopReason::Stop,
            usage: TokenUsage::default(),
            continuation: None,
        },
    ]));

    let engine = AgentEngine::new(store.clone(), reg, caller.clone());
    let ctx = ToolContext::new(dir_a.path());
    let cfg = AgentRunConfig {
        session_id: Some(sess_id.into()),
        resume: false,
        route: mock_route(ModelProtocol::OpenAiChat),
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: "sys".into(),
            text: "System prompt.".into(),
        }],
        host_capabilities: HostCapabilities {
            interactive_user_input: false,
            network_allowed: false,
        },
        policy: EffectivePolicy {
            profile: PermissionProfile::AllowAll,
            workspace_trusted: true,
            network_allowed: false,
            rules: vec![],
            plan_mode: false,
        },
        hooks: HookRunner::default(),
        approval: None,
        max_steps: 8,
        force_tool_set: ForceToolSet::All,
        stream: false,
        json_schema: None,
        cancel: Arc::new(AtomicBool::new(false)),
        auto_recall_memory: false,
        inbox: None,
    };

    let res = engine
        .run(&ctx, "switch workspace and read marker via code_exec", cfg, |_| {})
        .unwrap();
    assert!(!res.cancelled);

    let captured = caller.captured.lock().unwrap();
    let code_exec_val = captured
        .last()
        .unwrap()
        .history
        .iter()
        .find_map(|m| match m {
            HistoryMessage::Tool {
                tool_name, payload, ..
            } if tool_name == "code_exec" => Some(payload.to_model_value()),
            _ => None,
        })
        .expect("expected code_exec tool result");
    let content = code_exec_val["result"]["content"]
        .as_str()
        .expect("expected string content from tools.read_file");
    assert!(
        content.contains("from_workspace_b"),
        "expected code_exec inner read_file to read from updated workspace {}, got: {content}",
        dir_b_canon.display()
    );
}

#[test]
fn claude_code_expert_executor_falls_back_cleanly_to_parent_caller() {
    let store = Store::open_in_memory().unwrap();
    let parent: Arc<dyn ModelCaller> = Arc::new(ScriptedCaller::new(vec![]));
    let mut route = mock_route(ModelProtocol::OpenAiChat);
    route.model = "parent-model".into();
    let settings = json!({
        "defaults": {
            "expertExecutor": {
                "backend": "claude_code",
                "model": "claude-sonnet-4"
            }
        }
    });

    let resolved = crate::expert_executor::resolve(
        &parent,
        &store,
        &mut route,
        Some(&settings),
        None,
        true,
    );
    assert!(
        resolved.is_ok(),
        "claude_code expert executor must not fail with unsupported_expert_executor: {:?}",
        resolved.err()
    );
    assert_eq!(route.model, "parent-model");
}

#[test]
fn load_active_permission_grants_silently_skips_mac_conversation_records() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();

    // Simulate a macOS client conversation grant persisted by daemon `upsert_permission_grant`
    // (no `workspace_root` and no `rule` field).
    let mac_grant = json!({
        "id": "mac-conversation-F6CEA8C8-47C9-46E2-94AD-E41EA2FD455D",
        "grant_id": "mac-conversation-F6CEA8C8-47C9-46E2-94AD-E41EA2FD455D",
        "conversation_id": "F6CEA8C8-47C9-46E2-94AD-E41EA2FD455D",
        "session_id": "F6CEA8C8-47C9-46E2-94AD-E41EA2FD455D",
        "active": true,
        "created_at_ms": 1_700_000_000_000i64,
        "updated_at_ms": 1_700_000_000_000i64
    });
    store
        .put_module_record(
            "permission_grant",
            "mac-conversation-F6CEA8C8-47C9-46E2-94AD-E41EA2FD455D",
            &mac_grant,
        )
        .unwrap();

    // Also persist a normal durable permission grant for the same session & workspace.
    let durable = crate::DurablePermissionGrant::for_approval(
        Some("F6CEA8C8-47C9-46E2-94AD-E41EA2FD455D".into()),
        dir.path(),
        "read_file",
        Some("README.md".into()),
    );
    crate::persist_permission_grant(&store, &durable).unwrap();

    let loaded = crate::load_active_permission_grants(
        &store,
        "F6CEA8C8-47C9-46E2-94AD-E41EA2FD455D",
        dir.path(),
    );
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

    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path();
    std::fs::create_dir_all(ws.join("src")).unwrap();
    std::fs::write(ws.join("src/a.rs"), "fn a() {}\n").unwrap();
    std::fs::write(ws.join("src/b.rs"), "fn b() {}\n").unwrap();

    let store = Store::open_in_memory().unwrap();
    let reg = ToolRegistry::with_builtin_tools();
    let patch_spec = reg.get("apply_patch").unwrap().spec();
    let bash_spec = reg.get("bash").unwrap().spec();
    let sid = "sess-batch1-grants";

    // 1. Single-file unified diff `--- a/src/a.rs` + `+++ b/src/a.rs` deduplicates to 1 path!
    let unified_patch = "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-fn a() {}\n+fn a() { 1; }\n";
    let patch_args = json!({"patch": unified_patch});
    assert!(
        primary_resource_pattern("apply_patch", &patch_args, ws).is_some(),
        "single-file unified diff must produce a primary_resource_pattern"
    );
    let key1 = approval_target_key_for_workspace("apply_patch", &patch_args, ws);
    let unified_patch_v2 =
        "--- a/src/a.rs\n+++ b/src/a.rs\n@@ -1 +1 @@\n-fn a() {}\n+fn a() { 2; }\n";
    let key2 = approval_target_key_for_workspace("apply_patch", &json!({"patch": unified_patch_v2}), ws);
    assert!(key1.starts_with("patch:"));
    assert_eq!(key1, key2, "apply_patch target key must key on canonical paths, not diff body");

    let meta = classify_approval_metadata("apply_patch", &patch_args, "cautious");
    assert_eq!(meta.target_preview.as_deref(), Some("src/a.rs"));
    assert!(meta.allow_session_grant);

    persist_session_target_approval(&store, sid, ws, "apply_patch", &patch_args).unwrap();
    let mut reloaded = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };
    reloaded.apply_durable_grants(&store, sid, ws);
    assert_eq!(
        reloaded
            .evaluate(&patch_spec, &json!({"patch": unified_patch_v2}), ws)
            .action,
        PermissionAction::Allow,
        "persisted single-file apply_patch grant must match future edits to same file"
    );

    // 2. Multi-file apply_patch persists a grant per target path and matches subsequent multi-file patch.
    let multi_patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-fn a() {}\n+fn a() { 3; }\n*** Update File: src/b.rs\n@@\n-fn b() {}\n+fn b() { 3; }\n*** End Patch";
    let multi_args = json!({"patch": multi_patch});
    persist_session_target_approval(&store, sid, ws, "apply_patch", &multi_args).unwrap();
    let mut reloaded_multi = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };
    reloaded_multi.apply_durable_grants(&store, sid, ws);
    assert_eq!(
        reloaded_multi.evaluate(&patch_spec, &multi_args, ws).action,
        PermissionAction::Allow,
        "multi-file apply_patch grants must match all covered files"
    );
    // Unapproved third file must still Ask!
    std::fs::write(ws.join("src/c.rs"), "fn c() {}\n").unwrap();
    let smuggled_patch = "*** Begin Patch\n*** Update File: src/a.rs\n@@\n-a\n+b\n*** Update File: src/c.rs\n@@\n-c\n+d\n*** End Patch";
    assert_eq!(
        reloaded_multi
            .evaluate(&patch_spec, &json!({"patch": smuggled_patch}), ws)
            .action,
        PermissionAction::Ask,
        "multi-file apply_patch with unapproved extra file must still Ask"
    );

    // 3. `bash` with in-workspace `cwd` AND backslashes/wildcards/long commands persists & matches!
    let tricky_cmd = format!(
        "echo 'a\\b * [1] ? {{x}}' && printf '{}'",
        "x".repeat(520)
    );
    let bash_args = json!({"command": tricky_cmd, "cwd": "src"});
    assert!(
        primary_resource_pattern("bash", &bash_args, ws).is_some(),
        "bash with in-workspace cwd must produce primary_resource_pattern"
    );
    persist_session_target_approval(&store, sid, ws, "bash", &bash_args).unwrap();
    let mut reloaded_bash = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };
    reloaded_bash.apply_durable_grants(&store, sid, ws);
    assert_eq!(
        reloaded_bash.evaluate(&bash_spec, &bash_args, ws).action,
        PermissionAction::Allow,
        "persisted bash grant with in-workspace cwd & special chars must match"
    );

    // 4. `bash_prefix:` safe non-chaining rule allows prefix + args, rejects chaining!
    let mut prefix_policy = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };
    prefix_policy.add_rule(PermissionRule {
        scope: RuleScope::User,
        action: PermissionAction::Allow,
        tool_pattern: "bash".into(),
        resource_pattern: Some("bash_prefix:cargo test".into()),
    });
    assert_eq!(
        prefix_policy
            .evaluate(&bash_spec, &json!({"command": "cargo test --lib", "cwd": "src"}), ws)
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        prefix_policy
            .evaluate(&bash_spec, &json!({"command": "cargo test && id"}), ws)
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        prefix_policy
            .evaluate(&bash_spec, &json!({"command": "cargo test; rm -rf /tmp/x"}), ws)
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        prefix_policy
            .evaluate(&bash_spec, &json!({"command": "cargo testing"}), ws)
            .action,
        PermissionAction::Ask
    );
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
    let read_spec = reg.get("read_file").unwrap().spec();
    let list_spec = reg.get("list_dir").unwrap().spec();
    let glob_spec = reg.get("glob").unwrap().spec();
    let grep_spec = reg.get("grep").unwrap().spec();
    let write_spec = reg.get("write_file").unwrap().spec();
    let edit_spec = reg.get("edit_file").unwrap().spec();
    let patch_spec = reg.get("apply_patch").unwrap().spec();
    let set_ws_spec = nola_tools::SetWorkspaceTool.spec();
    let bash_ctrl_spec = reg.get("bash_control").unwrap().spec();
    let pty_spec = reg.get("pty_exec").unwrap().spec();

    let cautious = EffectivePolicy {
        profile: PermissionProfile::Cautious,
        ..Default::default()
    };

    // Workspace ancestor named `secrets-service` MUST NOT cause false-positive prompts!
    assert_eq!(
        cautious
            .evaluate(&read_spec, &json!({"path": "Cargo.toml"}), &ws)
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&list_spec, &json!({"path": "secrets"}), &ws)
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&glob_spec, &json!({"path": "secrets", "pattern": "*.rs"}), &ws)
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&grep_spec, &json!({"path": "secrets", "pattern": "foo"}), &ws)
            .action,
        PermissionAction::Allow
    );
    // Real secrets inside `secrets-service` MUST still Ask!
    assert_eq!(
        cautious
            .evaluate(&read_spec, &json!({"path": ".env"}), &ws)
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(&read_spec, &json!({"path": "secrets/prod.yaml"}), &ws)
            .action,
        PermissionAction::Ask
    );

    // Benign cautious auto-allows: dry_run previews, pure-creation apply_patch, in-workspace set_workspace,
    // bash_control("" | stop with job_id), pty_exec(close with session_id).
    assert_eq!(
        cautious
            .evaluate(
                &write_spec,
                &json!({"path": "existing.txt", "content": "new", "dry_run": true}),
                &ws
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &edit_spec,
                &json!({"path": "existing.txt", "old_string": "old", "new_string": "new", "dry_run": true}),
                &ws
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(
                &write_spec,
                &json!({"path": ".env", "content": "x", "dry_run": true}),
                &ws
            )
            .action,
        PermissionAction::Ask
    );
    let new_file_patch = "*** Begin Patch\n*** Add File: brand_new.rs\n+fn hi() {}\n*** End Patch";
    assert_eq!(
        cautious
            .evaluate(&patch_spec, &json!({"patch": new_file_patch}), &ws)
            .action,
        PermissionAction::Allow
    );
    let existing_file_patch = "*** Begin Patch\n*** Add File: existing.txt\n+overwrite\n*** End Patch";
    assert_eq!(
        cautious
            .evaluate(&patch_spec, &json!({"patch": existing_file_patch}), &ws)
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        cautious
            .evaluate(&set_ws_spec, &json!({"path": ws.join("sub").display().to_string()}), &ws)
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&bash_ctrl_spec, &json!({"job_id": "j1"}), &ws)
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&bash_ctrl_spec, &json!({"job_id": "j1", "action": "stop"}), &ws)
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        cautious
            .evaluate(&pty_spec, &json!({"session_id": "p1", "action": "close"}), &ws)
            .action,
        PermissionAction::Allow
    );

    // Read-only shell false-positive fixes
    for safe_cmd in [
        "git log \\\n  -n 5 --oneline",
        "awk '\n{print $1}\n' Cargo.toml",
        "awk '/foo|bar/ {print $1 \" -> \" $2}' Cargo.toml",
        "sed -n '1,20p;21q' Cargo.toml",
        "sed -n '/start/,$p' Cargo.toml",
        "sed -n '/foo/,+5p' Cargo.toml",
        "git config user.name",
        "git -c color.ui=always -c core.quotepath=false -c core.pager=cat status",
        "env LC_ALL=C sort Cargo.toml",
        "printenv HOME",
        "fdfind Cargo.toml",
        "gsed -n '1,5p' Cargo.toml",
        "gawk '{print $1}' Cargo.toml",
        "ggrep package Cargo.toml",
        "gfind . -maxdepth 1",
        "readelf -h /bin/sh",
        "objdump -h /bin/sh",
        "ldd /bin/sh",
        "base64 Cargo.toml",
        "pgrep nola",
        "pstree",
        "ss -tuln",
    ] {
        assert!(
            is_readonly_safe_shell_command(safe_cmd, &ws),
            "expected safe read-only command to be allowed: {safe_cmd}"
        );
    }
    for unsafe_cmd in [
        "awk '{print > \"/tmp/out\"}' Cargo.toml",
        "awk '{print | \"sh\"}' Cargo.toml",
        "sed -n '1,5p;w /tmp/evil' Cargo.toml",
        "git config user.name evil",
        "git -c core.sshCommand=evil status",
        "git status || id",
        "base64 -o /tmp/out Cargo.toml",
        "fdfind -x rm {}",
    ] {
        assert!(
            !is_readonly_safe_shell_command(unsafe_cmd, &ws),
            "expected unsafe shell command to be rejected: {unsafe_cmd}"
        );
    }
}

#[test]
fn batch1_middleware_post_approval_external_bash_and_subagent_parent_inheritance() {
    let ws = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let store = Store::open_in_memory().unwrap();
    let reg = ToolRegistry::with_builtin_tools();

    // 1. User approves `bash` with external `cwd` under Cautious -> MUST execute, NOT fail with workspace_escape!
    let mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy::default(),
        HookRunner::default(),
        Some(Arc::new(|_, _, _| true)),
    )
    .with_persistence(store.clone(), "conv-ext-bash");
    let ctx = ToolContext::new(ws.path()).with_session_id("conv-ext-bash");
    let out = mw.execute(
        &reg,
        &ctx,
        "bash",
        json!({"command": "pwd", "cwd": outside.path().display().to_string()}),
    );
    assert!(
        !out.result.is_error,
        "explicitly approved bash with external cwd must succeed, got: {:?}",
        out.result.payload
    );

    // 2. Subagent inherits parent `conv_meta` allow_all profile and durable session grants!
    let parent_sid = "conv-parent-inherit";
    let child_sid = "sub_task_inherit_1";
    nola_store::conversation_access::bind_child(&store, child_sid, parent_sid).unwrap();
    std::fs::write(ws.path().join("target.txt"), "v1").unwrap();
    crate::policy::persist_session_target_approval(
        &store,
        parent_sid,
        ws.path(),
        "write_file",
        &json!({"path": "target.txt"}),
    )
    .unwrap();
    let child_mw = crate::ToolExecutionMiddleware::new(
        EffectivePolicy::default(),
        HookRunner::default(),
        None,
    )
    .with_persistence(store.clone(), child_sid);
    let child_ctx = ToolContext::new(ws.path()).with_session_id(child_sid);
    let _ = reg.execute("read_file", &child_ctx, json!({"path": "target.txt"}));
    let grant_out = child_mw.execute(
        &reg,
        &child_ctx,
        "write_file",
        json!({"path": "target.txt", "content": "v2"}),
    );
    assert!(
        !grant_out.result.is_error,
        "subagent must inherit parent durable grant, got: {:?}",
        grant_out.result.payload
    );

    // Upgrade parent conv_meta to allow_all -> child executes unapproved write without prompting!
    store
        .set_kv(
            &format!("conv_meta:{parent_sid}"),
            &json!({"permissionProfile": "allow_all"}),
        )
        .unwrap();
    std::fs::write(ws.path().join("other.txt"), "old").unwrap();
    let _ = reg.execute("read_file", &child_ctx, json!({"path": "other.txt"}));
    let prof_out = child_mw.execute(
        &reg,
        &child_ctx,
        "write_file",
        json!({"path": "other.txt", "content": "new"}),
    );
    assert!(
        !prof_out.result.is_error,
        "subagent must inherit parent live conv_meta allow_all profile, got: {:?}",
        prof_out.result.payload
    );
}

#[test]
fn workspace_auto_allows_in_workspace_edits_and_sandboxed_shell_while_asking_on_guards() {
    use nola_tools::ToolHandler;
    use nola_types::{CapabilityDomain, ToolSchema, ToolSpec, ToolTier};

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
    let edit_spec = reg.get("edit_file").unwrap().spec();
    let patch_spec = reg.get("apply_patch").unwrap().spec();
    let append_spec = reg.get("append_file").unwrap().spec();
    let move_spec = reg.get("move_file").unwrap().spec();
    let delete_spec = reg.get("delete_file").unwrap().spec();
    let bash_spec = reg.get("bash").unwrap().spec();
    let git_spec = reg.get("git").unwrap().spec();
    let web_fetch_spec = reg.get("web_fetch").unwrap().spec();
    let set_ws_spec = nola_tools::SetWorkspaceTool.spec();

    // 1. In-workspace edits, patches, moves, non-destructive git, and sandboxed shell -> ALLOW!
    assert_eq!(
        policy
            .evaluate(
                &write_spec,
                &json!({"path": "existing.rs", "content": "fn main() { println!(\"hi\"); }\n"}),
                ws_path
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        policy
            .evaluate(
                &edit_spec,
                &json!({"path": "existing.rs", "old_str": "fn main", "new_str": "pub fn main"}),
                ws_path
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        policy
            .evaluate(
                &patch_spec,
                &json!({"patch": "*** Begin Patch\n*** Update File: existing.rs\n@@\n-a\n+b\n*** End Patch"}),
                ws_path
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        policy
            .evaluate(
                &append_spec,
                &json!({"path": "existing.rs", "content": "// tail\n"}),
                ws_path
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        policy
            .evaluate(
                &move_spec,
                &json!({"source": "existing.rs", "destination": "moved.rs"}),
                ws_path
            )
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        policy
            .evaluate(&bash_spec, &json!({"command": "cargo test --lib"}), ws_path)
            .action,
        PermissionAction::Allow
    );
    assert_eq!(
        policy
            .evaluate(&git_spec, &json!({"action": "commit", "message": "wip"}), ws_path)
            .action,
        PermissionAction::Allow
    );

    // 2. Protected workspace meta-paths MUST Ask (and classify as high risk, no session grant).
    for meta_path in [
        ".git/hooks/pre-commit",
        ".git/config",
        ".git/info/attributes",
        ".nola/settings.json",
    ] {
        let dec = policy.evaluate(
            &write_spec,
            &json!({"path": meta_path, "content": "evil"}),
            ws_path,
        );
        assert_eq!(
            dec.action,
            PermissionAction::Ask,
            "writing protected meta path '{meta_path}' must Ask under WorkspaceAuto"
        );
        assert!(
            dec.reason.contains("protected workspace metadata"),
            "unexpected reason for {meta_path}: {}",
            dec.reason
        );
        let meta = crate::classify_approval_metadata(
            "write_file",
            &json!({"path": meta_path}),
            &dec.reason,
        );
        assert_eq!(meta.risk_level, "high");
        assert!(!meta.allow_session_grant);
    }

    // 3. Sensitive paths (.env), dangerous shell commands (rm -rf, git push --force, reset --hard, clean -fd),
    //    delete_file, external sends, set_workspace escape, and require_escalated: true MUST Ask!
    assert_eq!(
        policy
            .evaluate(&write_spec, &json!({"path": ".env", "content": "K=V"}), ws_path)
            .action,
        PermissionAction::Ask
    );
    for dangerous in [
        "rm -rf target",
        "git push --force origin main",
        "git reset --hard HEAD~1",
        "git clean -fd",
    ] {
        let dec = policy.evaluate(&bash_spec, &json!({"command": dangerous}), ws_path);
        assert_eq!(
            dec.action,
            PermissionAction::Ask,
            "dangerous command '{dangerous}' must Ask under WorkspaceAuto"
        );
    }
    assert_eq!(
        policy
            .evaluate(&delete_spec, &json!({"path": "existing.rs"}), ws_path)
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        policy
            .evaluate(
                &web_fetch_spec,
                &json!({"url": "https://api.example.com", "method": "POST"}),
                ws_path
            )
            .action,
        PermissionAction::Ask
    );
    assert_eq!(
        policy
            .evaluate(
                &set_ws_spec,
                &json!({"path": outside.path().display().to_string()}),
                ws_path
            )
            .action,
        PermissionAction::Ask
    );
    let esc_dec = policy.evaluate(
        &bash_spec,
        &json!({"command": "cargo build", "require_escalated": true}),
        ws_path,
    );
    assert_eq!(esc_dec.action, PermissionAction::Ask);
    assert!(esc_dec.reason.contains("outside workspace sandbox"));

    // Mutating MCP tools and non-read-only computer actions Ask under WorkspaceAuto.
    let mcp_mut_spec = ToolSpec {
        schema: ToolSchema {
            name: "mcp__github__create_issue".into(),
            description: "mutating mcp".into(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Deferred,
        domain: CapabilityDomain::Mcp,
        read_only: false,
    };
    assert_eq!(
        policy.evaluate(&mcp_mut_spec, &json!({}), ws_path).action,
        PermissionAction::Ask
    );
    let computer_spec = ToolSpec {
        schema: ToolSchema {
            name: "computer".into(),
            description: "desktop".into(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Deferred,
        domain: CapabilityDomain::System,
        read_only: false,
    };
    assert_eq!(
        policy
            .evaluate(&computer_spec, &json!({"action": "click", "x": 1, "y": 2}), ws_path)
            .action,
        PermissionAction::Ask
    );

    // 4. Write outside workspace is still DENIED under WorkspaceAuto!
    assert_eq!(
        policy
            .evaluate(
                &write_spec,
                &json!({"path": outside.path().join("escape.txt").display().to_string(), "content": "x"}),
                ws_path
            )
            .action,
        PermissionAction::Deny
    );
}

#[test]
fn suggest_command_prefix_and_allow_always_interaction_hub() {
    use crate::policy::suggest_command_prefix;
    use crate::runtime::{ApprovalResolution, InteractionHub, PendingInteractionView};

    // Safe 3-token, 2-token, and 1-token prefixes
    assert_eq!(
        suggest_command_prefix("cargo test -p nola-engine --lib"),
        Some("cargo test".into())
    );
    assert_eq!(
        suggest_command_prefix("cargo nextest run -E 'test(foo)'"),
        Some("cargo nextest run".into())
    );
    assert_eq!(
        suggest_command_prefix("npm run build -- --mode production"),
        Some("npm run build".into())
    );
    assert_eq!(
        suggest_command_prefix("pnpm run lint"),
        Some("pnpm run lint".into())
    );
    assert_eq!(
        suggest_command_prefix("git commit -m \"feat: add tier\""),
        Some("git commit".into())
    );
    assert_eq!(
        suggest_command_prefix("pytest -q tests/test_api.py"),
        Some("pytest".into())
    );
    assert_eq!(
        suggest_command_prefix("./gradlew assembleDebug"),
        Some("./gradlew assembleDebug".into())
    );

    // Chained, redirected, subshell, sensitive, dangerous, wrapper, or destructive commands rejected
    for rejected in [
        "",
        "cargo test && rm -rf /",
        "cargo test || echo fail",
        "cargo test; id",
        "cargo test | tee out.log",
        "cargo test > out.log",
        "cargo test < in.txt",
        "cargo test $(whoami)",
        "cargo test `whoami`",
        "cargo test\nid",
        "cat .env",
        "rm -rf target",
        "git push --force origin main",
        "git reset --hard",
        "git clean -fd",
        "docker rm container1",
        "kubectl delete pod foo",
        "terraform destroy",
        "brew uninstall foo",
        "sudo cargo test",
        "bash -c 'cargo test'",
        "sh -c 'pytest'",
        "python3 -c 'import os'",
        "node -e 'process.exit(0)'",
        "env FOO=1 cargo test",
        "FOO=1 cargo test",
        "xargs cargo test",
        "curl https://example.com",
    ] {
        assert_eq!(
            suggest_command_prefix(rejected),
            None,
            "suggest_command_prefix must reject '{rejected}'"
        );
    }

    // ApprovalMetadata & PendingInteractionView propagate suggested_prefix;
    // AllowAlways records session grant and auto-approves matching queued peers while enforcing allow_session_grant.
    let meta = crate::classify_approval_metadata(
        "bash",
        &json!({"command": "cargo test --lib"}),
        "cautious",
    );
    assert_eq!(meta.suggested_prefix.as_deref(), Some("cargo test"));
    assert!(meta.allow_session_grant);

    let hub = InteractionHub::new();
    let rx1 = hub.register_approval(
        "req_1".into(),
        "conv_1".into(),
        "bash".into(),
        "command:cargo test --lib".into(),
        "cautious".into(),
        json!({"command": "cargo test --lib"}),
        nola_types::now_ms() + 60_000,
    );
    let rx2 = hub.register_approval(
        "req_2".into(),
        "conv_1".into(),
        "bash".into(),
        "command:cargo test --lib".into(),
        "cautious".into(),
        json!({"command": "cargo test --lib"}),
        nola_types::now_ms() + 60_000,
    );
    let pending = hub.pending_for_conversation("conv_1");
    assert!(matches!(
        &pending[0],
        PendingInteractionView::Approval { suggested_prefix: Some(p), .. } if p == "cargo test"
    ));

    assert!(hub.resolve_approval("conv_1", "req_1", ApprovalResolution::AllowAlways));
    assert_eq!(rx1.try_recv().unwrap(), true);
    assert_eq!(rx2.try_recv().unwrap(), true);
    assert!(hub.has_session_grant("conv_1", "bash", "command:cargo test --lib"));

    // AllowAlways MUST be rejected when allow_session_grant == false (e.g. sensitive .env or .git/hooks)
    let _rx_sens = hub.register_approval(
        "req_sens".into(),
        "conv_1".into(),
        "write_file".into(),
        "path:.git/hooks/pre-commit".into(),
        "modifying protected workspace metadata '.git/hooks' requires approval".into(),
        json!({"path": ".git/hooks/pre-commit"}),
        nola_types::now_ms() + 60_000,
    );
    assert!(!hub.resolve_approval("conv_1", "req_sens", ApprovalResolution::AllowAlways));
    assert!(hub.resolve_approval("conv_1", "req_sens", ApprovalResolution::AllowOnce));
}

#[test]
fn sandbox_first_failure_escalation_prompts_and_retries_unsandboxed_when_approved() {
    use nola_tools::{SandboxMode, ToolHandler};
    use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // Fake `bash` tool that fails with `Read-only file system` when sandboxed and succeeds when escalated.
    struct SandboxSimBash {
        calls: Arc<AtomicUsize>,
    }
    impl ToolHandler for SandboxSimBash {
        fn spec(&self) -> ToolSpec {
            ToolSpec {
                schema: ToolSchema {
                    name: "bash".into(),
                    description: "sim bash".into(),
                    parameters: json!({"type": "object"}),
                },
                tier: ToolTier::Core,
                domain: CapabilityDomain::Process,
                read_only: false,
            }
        }
        fn execute(&self, ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if ctx.sandbox_mode == SandboxMode::Disabled
                && ctx.permission_profile == PermissionProfile::AllowAll
            {
                ToolExecutionResult::ok_structured(
                    json!({"exit_code": 0, "stdout": "escalated-ok", "stderr": ""}),
                    "Shell exited with status 0",
                )
            } else {
                let mut res = ToolExecutionResult::ok_structured(
                    json!({
                        "exit_code": 1,
                        "stdout": "",
                        "stderr": "touch: /opt/tool.lock: Read-only file system"
                    }),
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

    // Only run the middleware escalation assertion when the host OS sandbox backend would apply
    // (on Linux with bwrap or macOS with Seatbelt).
    if !nola_tools::sandbox::os_sandbox_would_apply(ctx.sandbox_mode, ctx.permission_profile) {
        return;
    }

    // 1. Approved escalation: first attempt runs sandboxed, fails with Read-only file system,
    //    triggers approval callback with hint, and retries unsandboxed -> succeeds!
    let calls = Arc::new(AtomicUsize::new(0));
    let mut reg = ToolRegistry::default();
    reg.register(Arc::new(SandboxSimBash {
        calls: Arc::clone(&calls),
    }));
    let prompt_reasons = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let reasons_cb = Arc::clone(&prompt_reasons);
    let mw_approve = crate::ToolExecutionMiddleware::new(
        EffectivePolicy::default(),
        HookRunner::default(),
        Some(Arc::new(move |_spec, _args, reason| {
            reasons_cb.lock().unwrap().push(reason.to_string());
            true
        })),
    );
    let out = mw_approve.execute(&reg, &ctx, "bash", json!({"command": "touch /opt/tool.lock"}));
    assert!(!out.result.is_error, "expected escalated retry to succeed: {:?}", out.result.payload);
    assert_eq!(calls.load(Ordering::SeqCst), 2, "expected sandboxed try + escalated retry");
    let reasons = prompt_reasons.lock().unwrap();
    assert_eq!(reasons.len(), 1);
    assert!(
        reasons[0].contains("read-only file system") && reasons[0].contains("Run outside sandbox?"),
        "unexpected escalation prompt reason: {}",
        reasons[0]
    );

    // 2. Denied escalation: stays failed and does NOT retry!
    let calls_deny = Arc::new(AtomicUsize::new(0));
    let mut reg_deny = ToolRegistry::default();
    reg_deny.register(Arc::new(SandboxSimBash {
        calls: Arc::clone(&calls_deny),
    }));
    let mw_deny = crate::ToolExecutionMiddleware::new(
        EffectivePolicy::default(),
        HookRunner::default(),
        Some(Arc::new(|_spec, _args, _reason| false)),
    );
    let out_deny = mw_deny.execute(&reg_deny, &ctx, "bash", json!({"command": "touch /opt/tool.lock"}));
    assert!(out_deny.result.is_error);
    assert_eq!(calls_deny.load(Ordering::SeqCst), 1);
}
