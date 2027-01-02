// SPDX-License-Identifier: AGPL-3.0-only
//! Registered-tool contracts and agent workflows using a scripted model and real tool handlers.
//!
//! Covers:
//! 1. Compare verified successes and explicit rejection paths with the runtime registry.
//!    Network policy and desktop status probes do not certify live Internet search or GUI automation.
//! 2. Real multi-file coding refactor + Jupyter notebook + Git + PTY + background shell
//!    control + QuickJS code_exec + workspace checkpoints end-to-end via `AgentEngine`.
//! 3. Heavy 12-round interleaved reasoning + tools + PNG/SVG/CSV deliverable generation +
//!    multimodal vision `read_file` + chronological text splitting + O(1) journal storage.
//! 4. Interactive planning (`update_agent_todos`, `propose_agent_plan`, `request_user_input`),
//!    A2UI (inline ```` ```nola-ui ```` JSX compiler), and subagent/expert orchestration
//!    (`spawn_agent`, `task_control`, `list_experts`, `delegate_expert`).
//! 5. Cross-session memory + 7-tool codebase intelligence + skills + goals/SOPs +
//!    indexed local data sources (`document_search`) + automations/rooms/messaging.
//! 6. Deferred tool discovery (`tool_search`), unknown-tool recovery, malformed/undeclared arg
//!    self-correction, `Cautious` permission denial recovery, and multilingual/ambiguous
//!    capability-name routing guardrails (`AGENTS.md`).
//! 7. Real loopback Streamable HTTP MCP server discovery, tool/resource/prompt execution,
//!    permission gating (`Cautious` deny vs `AllowAll` allow), and disconnect isolation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use nola_engine::{
    load_session_plan, load_session_todos, register_planning_tools, register_subagent_tools,
    AgentEngine, AgentEvent, AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner,
    ModelCaller, PlanningState, SubagentManager,
};
use nola_llm::LlmError;
use nola_mcp::McpManager;
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_tools::{OutputStore, ToolContext, ToolRegistry};
use nola_types::{
    FrozenSystemBlock, HostCapabilities, McpServerConfig, McpTransport, ModelCapabilities,
    ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta, ModelToolCall,
    NormalizedModelResponse, PermissionProfile, StructuredModelRequest, TokenUsage,
    ToolModelPayload,
};
use serde_json::{json, Value};

// ============================================================================
// Shared Harness Helpers
// ============================================================================

struct ScriptedCaller {
    turns: Mutex<VecDeque<NormalizedModelResponse>>,
    seen_requests: Mutex<Vec<StructuredModelRequest>>,
}

impl ScriptedCaller {
    fn new(turns: Vec<NormalizedModelResponse>) -> Self {
        Self {
            turns: Mutex::new(VecDeque::from(turns)),
            seen_requests: Mutex::new(Vec::new()),
        }
    }

    fn requests(&self) -> Vec<StructuredModelRequest> {
        self.seen_requests.lock().unwrap().clone()
    }
}

impl ModelCaller for ScriptedCaller {
    fn call(
        &self,
        _route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.seen_requests.lock().unwrap().push(req.clone());
        let resp = self.turns.lock().unwrap().pop_front()
            .ok_or_else(|| LlmError::Wire("Unexpected request after the scripted turns ended".into()))?;
        if stream {
            if let Some(ref r) = resp.reasoning {
                on_delta(ModelStreamDelta::Reasoning(r.clone()));
            }
            if !resp.content.is_empty() {
                on_delta(ModelStreamDelta::Text(resp.content.clone()));
            }
        }
        Ok(resp)
    }
}

fn test_route(image_input: bool) -> ModelRouteConfig {
    ModelRouteConfig {
        data_tier: None, generation: Default::default(),
        connection_id: "scripted".into(),
        model: "scripted-reasoner".into(),
        endpoint: "http://127.0.0.1:1/v1".into(),
        protocol: ModelProtocol::OpenAiChat,
        api_key: "sk-test".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(4096),
        temperature: Some(0.2),
        top_p: None,
        top_k: None,
        reasoning_effort: Some("medium".into()),
        capabilities: ModelCapabilities {
            stream_reasoning: true,
            tool_calls: true,
            image_input,
            reasoning: true,
            sampling_parameters: true,
            ..Default::default()
        },
        prompt_cache_key: None,
        headers: Default::default(),
    }
}

fn test_policy(profile: PermissionProfile) -> EffectivePolicy {
    EffectivePolicy {
        profile,
        workspace_trusted: true,
        network_allowed: true,
        rules: vec![],
        plan_mode: false,
        read_only: false,
        domain_ask_patterns: vec![],
    }
}

fn run_cfg(
    session_id: &str,
    resume: bool,
    profile: PermissionProfile,
    image_input: bool,
) -> AgentRunConfig {
    AgentRunConfig {
        session_id: Some(session_id.into()),
        resume,
        route: test_route(image_input),
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: "sys".into(),
            text: "You are Nola, a precise local-first assistant.".into(),
        }],
        host_capabilities: HostCapabilities::default(),
        policy: test_policy(profile),
        hooks: HookRunner::default(),
        approval: None,
        max_steps: 40,
        force_tool_set: ForceToolSet::Auto,
        stream: true,
        json_schema: None,
        cancel: Arc::new(AtomicBool::new(false)),
        auto_recall_memory: false,
        inbox: None,
    }
}

fn step_tools(
    reasoning: Option<&str>,
    content: &str,
    calls: Vec<(&str, &str, Value)>,
) -> NormalizedModelResponse {
    NormalizedModelResponse {
        response_id: Some("r".into()),
        response_model: Some("scripted-reasoner".into()),
        content: content.into(),
        reasoning: reasoning.map(ToString::to_string),
        tool_calls: calls
            .into_iter()
            .map(|(id, name, arguments)| ModelToolCall {
                call_id: id.into(),
                name: name.into(),
                arguments,
            })
            .collect(),
        stop_reason: ModelStopReason::ToolCalls,
        usage: TokenUsage {
            input_tokens: 120,
            output_tokens: 60,
            ..Default::default()
        },
        continuation: None,
    }
}

fn step_final(reasoning: Option<&str>, content: &str) -> NormalizedModelResponse {
    NormalizedModelResponse {
        response_id: Some("r_final".into()),
        response_model: Some("scripted-reasoner".into()),
        content: content.into(),
        reasoning: reasoning.map(ToString::to_string),
        tool_calls: vec![],
        stop_reason: ModelStopReason::Stop,
        usage: TokenUsage {
            input_tokens: 160,
            output_tokens: 45,
            ..Default::default()
        },
        continuation: None,
    }
}

const TINY_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53,
    0xDE, 0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, 0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00,
    0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D, 0xB0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E,
    0x44, 0xAE, 0x42, 0x60, 0x82,
];

fn init_git_repo(ws: &Path) {
    for args in [
        &["init", "-q"][..],
        &["config", "user.email", "qa@nola.local"],
        &["config", "user.name", "Nola QA"],
        &["add", "."],
        &["commit", "-q", "-m", "initial commit"],
    ] {
        let out = Command::new("git")
            .current_dir(ws)
            .args(args)
            .output()
            .expect("git command");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

fn build_full_registry(
    store: &Store,
    ws: &Path,
    caller: Arc<dyn ModelCaller>,
) -> (
    ToolRegistry,
    Arc<ModulesSuite>,
    Arc<PlanningState>,
    Arc<SubagentManager>,
) {
    let mut reg = ToolRegistry::with_builtin_tools();
    let suite = Arc::new(ModulesSuite::new(store.clone(), ws.to_path_buf(), None));
    suite.register_tools(&mut reg);
    let planning = Arc::new(PlanningState::default());
    register_planning_tools(store.clone(), &planning, &mut reg);
    let subagents = Arc::new(SubagentManager::new(store.clone(), caller));
    subagents.configure_parent(test_route(true), test_policy(PermissionProfile::AllowAll));
    register_subagent_tools(&subagents, &mut reg);
    (reg, suite, planning, subagents)
}

// ============================================================================
// Suite 1: Runtime registry and tool outcome matrix
// ============================================================================

#[test]
fn registered_tools_completeness_and_schema_security_matrix() {
    for run in 1..=2 {
        verify_registry_in_fresh_workspace(run);
    }
}

fn verify_registry_in_fresh_workspace(run: usize) {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(
        ws.join("src/math.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\npub fn mul(a: i32, b: i32) -> i32 { a * b }\n",
    )
    .unwrap();
    fs::write(ws.join("notes.md"), "# Notes\nInitial line\n").unwrap();
    fs::write(
        ws.join("demo.ipynb"),
        serde_json::to_string_pretty(&json!({
            "cells": [{"cell_type": "code", "source": ["print(1)\n"], "metadata": {}, "outputs": []}],
            "metadata": {},
            "nbformat": 4,
            "nbformat_minor": 5
        }))
        .unwrap(),
    )
    .unwrap();
    init_git_repo(&ws);

    // On disk, because Skills from GitHub are kept beside it.
    let store = Store::open(&dir.path().join("nola.db")).unwrap();
    let caller: Arc<dyn ModelCaller> =
        Arc::new(ScriptedCaller::new(vec![step_final(None, "subagent ok"), step_final(None, "expert ok")]));
    let (reg, suite, planning, _subagents) = build_full_registry(&store, &ws, caller);
    planning.set_user_input_callback(Some(Arc::new(|_q, opts| {
        opts.first().cloned().or_else(|| Some("confirmed".into()))
    })));

    // 1. Validate EVERY registered tool schema contract
    let all_specs = reg.all_specs();
    let all_names: BTreeSet<String> = all_specs.iter().map(|s| s.schema.name.clone()).collect();
    for spec in &all_specs {
        assert!(
            !spec.schema.description.trim().is_empty(),
            "tool '{}' has empty description",
            spec.schema.name
        );
        assert_eq!(
            spec.schema.parameters.get("type").and_then(|v| v.as_str()),
            Some("object"),
            "tool '{}' parameters schema must be an object",
            spec.schema.name
        );
    }

    // 2. Execute EVERY SINGLE registered tool and record coverage
    let output_store = Arc::new(OutputStore::new(dir.path().join("outputs")));
    let (_, spilled_meta) = output_store
        .maybe_spill_payload_scoped(
            "sess-matrix",
            "read_file",
            &ToolModelPayload::Text("X".repeat(30_000)),
            1024,
        )
        .unwrap();

    let mut ctx = ToolContext::new(&ws).with_session_id("sess-matrix");
    ctx.interactive_user_input = true;
    ctx.output_store = output_store;
    let reg_arc = Arc::new(reg);

    let successful = std::cell::RefCell::new(BTreeSet::new());
    let rejected = std::cell::RefCell::new(BTreeSet::new());
    let invoke_ok = |name: &str, args: Value| -> nola_types::ToolExecutionResult {
        let res = reg_arc.execute(name, &ctx, args);
        assert!(
            !res.is_error,
            "tool '{name}' unexpectedly failed: {:?}",
            res.payload
        );
        successful.borrow_mut().insert(name.to_owned());
        res
    };
    let invoke_rejected = |name: &str, args: Value, code: &str| {
        let res = reg_arc.execute(name, &ctx, args);
        assert!(res.is_error, "{name} unexpectedly succeeded");
        assert_eq!(res.payload.to_model_value()["error"], code, "{name}: {:?}", res.payload);
        rejected.borrow_mut().insert(name.to_owned());
    };

    // Workspace, execution and search tools.
    invoke_ok("list_dir", json!({"path": "."}));
    invoke_ok("glob", json!({"pattern": "**/*.rs"}));
    invoke_ok("grep", json!({"pattern": "pub fn add"}));
    invoke_ok("workspace_status", json!({}));
    invoke_ok("repo_map", json!({"max_files": 20}));
    invoke_ok("file_outline", json!({"path": "src/math.rs"}));
    invoke_ok("read_file", json!({"path": "src/math.rs"}));
    invoke_ok(
        "read_many_files",
        json!({"paths": ["src/math.rs", "notes.md"]}),
    );
    invoke_ok(
        "write_file",
        json!({"path": "scratch.txt", "content": "hello\nworld\n"}),
    );
    invoke_ok(
        "edit_file",
        json!({"path": "scratch.txt", "old_text": "world", "new_text": "nola"}),
    );
    invoke_ok(
        "multi_edit_file",
        json!({
            "path": "src/math.rs",
            "edits": [
                {"old_text": "a + b", "new_text": "a.saturating_add(b)"},
                {"old_text": "a * b", "new_text": "a.saturating_mul(b)"}
            ]
        }),
    );
    invoke_ok(
        "append_file",
        json!({"path": "notes.md", "content": "Appended line\n"}),
    );
    invoke_ok("read_file", json!({"path": "notes.md"}));
    invoke_ok(
        "apply_patch",
        json!({
            "patch": "--- a/notes.md\n+++ b/notes.md\n@@ -1,3 +1,3 @@\n # Notes\n Initial line\n-Appended line\n+Patched line\n"
        }),
    );
    invoke_ok(
        "move_file",
        json!({"source": "scratch.txt", "destination": "moved.txt"}),
    );
    invoke_ok("delete_file", json!({"path": "moved.txt"}));
    invoke_ok("notebook", json!({"action": "read", "path": "demo.ipynb"}));
    invoke_ok(
        "workspace_checkpoint",
        json!({"action": "create", "label": "matrix-cp"}),
    );
    let same_ws = invoke_ok("set_workspace", json!({"path": ws})).payload.to_model_value();
    assert_eq!(same_ws["switched"], false);
    assert_eq!(same_ws["already_active"], true);
    invoke_ok("git", json!({"action": "status"}));
    invoke_ok("bash", json!({"command": "echo MATRIX_BASH_OK"}));
    let bg_job = invoke_ok(
        "bash",
        json!({"command": "sleep 0.2 && echo MATRIX_BG_OK", "background": true}),
    );
    let bg_job_id = bg_job.payload.to_model_value()["job_id"]
        .as_str()
        .expect("missing result identifier")
        .to_string();
    invoke_ok(
        "bash_control",
        json!({"action": "status", "job_id": bg_job_id}),
    );
    invoke_ok("pty_exec", json!({"command": "printf PTY_OK"}));
    assert_eq!(invoke_ok("code_exec", json!({"code": "return 6 * 7;"})).payload.to_model_value()["result"], 42);
    invoke_ok(
        "tool_output",
        json!({"action": "read", "output_id": spilled_meta.output_id, "offset_bytes": 0, "max_bytes": 64}),
    );
    invoke_ok("tool_search", json!({"query": "notebook"}));

    let lsp = invoke_ok("lsp", json!({"action": "list_servers"})).payload.to_model_value();
    assert!(lsp["servers"].is_array());
    invoke_rejected("web_fetch", json!({"url":"http://127.0.0.1:1/blocked"}), "ssrf_blocked");
    invoke_rejected("web_search", json!({"query":"nola", "undeclared_bad": true}), "undeclared_parameter_rejected");
    let browser = invoke_ok("browser", json!({"action":"status"})).payload.to_model_value();
    assert!(browser["running"].is_boolean());
    let computer = invoke_ok("computer", json!({"action":"status"})).payload.to_model_value();
    assert_eq!(computer["ok"], true);
    assert!(computer["text"].as_str().is_some_and(|text| text.contains("Platform:"))
        || computer["details"]["desktop_control_supported"] == false, "{computer}");

    // Module tools.
    invoke_ok("codebase_index", json!({}));
    invoke_ok("codebase_search", json!({"query": "add"}));
    invoke_ok("codebase_text_search", json!({"query": "saturating_add"}));
    invoke_ok("codebase_read_symbol", json!({"name": "add"}));
    invoke_ok("codebase_trace", json!({"symbol": "add"}));
    invoke_ok("codebase_architecture", json!({}));
    invoke_ok("codebase_coverage", json!({}));

    invoke_ok(
        "memory_save",
        json!({"title": "Codename", "content": "Project Helios uses Rust 2021.", "namespace": "project", "tags": ["arch"]}),
    );
    // Bot notes need a Bot: an ordinary project must not get a memory.md, a Bot's conversation writes its own.
    invoke_rejected("bot_memory_write", json!({"content": "nobody's note"}), "bot_required");
    assert!(!ws.join("memory.md").exists());
    let bot_home = dir.path().join("matrix-bot");
    let bot = nola_app::daemon::dispatch_command(&store, &suite, "bot_upsert", &json!({"name": "Matrix", "workspace_path": bot_home})).unwrap();
    assert_eq!(bot["bot"]["workspace_path"], json!(bot_home));
    store.set_kv("conv_meta:sess-matrix", &json!({"bot_id": bot["bot"]["id"]})).unwrap();
    invoke_ok("bot_memory_write", json!({"content": "matrix note"}));
    assert!(std::fs::read_to_string(bot_home.join("memory.md")).unwrap().contains("matrix note"));
    store.delete_kv("conv_meta:sess-matrix").unwrap();
    assert_eq!(invoke_ok("memory_search", json!({"query": "Helios"})).payload.to_model_value()["count"], 1);
    invoke_ok(
        "conversation_recall",
        json!({"action": "search", "query": "Helios"}),
    );
    invoke_ok("code_memory_snapshot", json!({}));

    invoke_ok("skill_load", json!({"name": "debugging"}));
    invoke_ok(
        "skill_skip",
        json!({"name": "debugging", "reason": "matrix check"}),
    );
    // github_skill tested via offline/validation error path so no external network flake
    invoke_rejected("github_skill", json!({"action": "list"}), "invalid_action");

    let goal_res = invoke_ok(
        "goal_manage",
        json!({"action": "create", "title": "Ship QA", "description": "Full tool coverage"}),
    );
    let goal_val = goal_res.payload.to_model_value();
    let goal_id = goal_val
        .get("id")
        .or_else(|| goal_val.get("goal_id"))
        .or_else(|| goal_val.pointer("/goal/id"))
        .and_then(|v| v.as_str())
        .expect("created goal id")
        .to_string();
    let sop_res = invoke_ok(
        "sop_manage",
        json!({"action": "create", "name": "Release SOP", "steps": ["Test", "Publish"]}),
    );
    let sop_val = sop_res.payload.to_model_value();
    let sop_id = sop_val
        .get("id")
        .or_else(|| sop_val.get("sop_id"))
        .or_else(|| sop_val.pointer("/sop/id"))
        .and_then(|v| v.as_str())
        .expect("created SOP id")
        .to_string();
    let run_state = invoke_ok(
        "sop_run_update",
        json!({"sop_id": sop_id, "step_index": 0, "status": "completed"}),
    ).payload.to_model_value();
    assert_eq!(run_state["status"], "running");
    let complete = invoke_ok("sop_run_update", json!({"run_id": run_state["id"], "step_index":1, "status":"completed"}));
    assert_eq!(complete.payload.to_model_value()["status"], "completed");
    invoke_rejected(
        "goal_complete",
        json!({"id": goal_id, "summary": "Completed in matrix"}), "goal_run_required",
    );

    invoke_ok("data_source_manage", json!({"action": "list"}));
    invoke_ok("document_search", json!({"query": "Initial"}));
    invoke_ok("automation_manage", json!({"action": "list"}));
    invoke_ok("messaging_manage", json!({"action": "list"}));
    invoke_ok("room_manage", json!({"action": "list_rooms"}));

    // `render_ui_surface` and `delete_ui_surface` are retired as LLM tools; dynamic UI runs
    // exclusively through the inline ```nola-ui JSX compiler (`StreamingUiCompiler`).
    assert!(reg_arc.get("render_ui_surface").is_none(), "render_ui_surface must not be registered");
    assert!(reg_arc.get("delete_ui_surface").is_none(), "delete_ui_surface must not be registered");
    {
        let mut compiler = nola_modules::intelligent_ui::StreamingUiCompiler::new();
        let owner = nola_modules::a2ui::UiSurfaceOwner {
            authority_id: "matrix-auth".into(),
            conversation_id: "default".into(),
            participant_id: "assistant".into(),
            context_id: "conversation".into(),
            originating_run_id: "matrix-run".into(),
            message_id: "matrix-msg".into(),
            part_id: String::new(),
        };
        let create_out = compiler.push_delta(
            "```nola-ui id=\"matrix-card\"\n<Text id=\"root\">Hello A2UI</Text>\n```\n",
        );
        let create_up = create_out.updates.into_iter().find(|u| u.is_final).expect("final create update");
        assert!(!create_up.is_delete);
        assert_eq!(create_up.surface_id, "matrix-card");
        let snap1 = nola_modules::a2ui::render_ui_surface_for_owner(&store, owner.clone(), &create_up.spec)
            .expect("render create")
            .expect("snapshot");
        assert_eq!(snap1.identity.surface_id, "matrix-card");

        let upd_out = compiler.push_delta(
            "```nola-ui\n<Text id=\"root\" surface_id=\"matrix-card\">Updated A2UI</Text>\n```\n",
        );
        let upd_up = upd_out.updates.into_iter().find(|u| u.is_final).expect("final update");
        assert!(!upd_up.is_delete);
        assert_eq!(upd_up.surface_id, "matrix-card");
        let snap2 = nola_modules::a2ui::render_ui_surface_for_owner(&store, owner, &upd_up.spec)
            .expect("render update")
            .expect("snapshot");
        assert!(snap2.revision > snap1.revision);

        let del_out = compiler.push_delta("```nola-ui\n<DeleteSurface id=\"matrix-card\" />\n```\n");
        let del_up = del_out.updates.into_iter().find(|u| u.is_final).expect("final delete");
        assert!(del_up.is_delete);
        assert_eq!(del_up.surface_id, "matrix-card");
        let del_snap = nola_modules::a2ui::delete_ui_surface(&store, "default", &del_up.surface_id)
            .expect("delete")
            .expect("deleted snapshot");
        assert_eq!(del_snap.phase, "deleted");
    }
    invoke_ok("local_model_manage", json!({"action": "list"}));
    invoke_ok("plugin_manage", json!({"action": "list"}));

    // Planning and delegation tools.
    invoke_ok(
        "update_agent_todos",
        json!({"todos": [{"id": "t1", "title": "Verify registered tools", "status": "completed"}]}),
    );
    invoke_ok(
        "propose_agent_plan",
        json!({"title": "QA Plan", "content": "1. Test all tools\n2. Verify E2E"}),
    );
    invoke_ok(
        "request_user_input",
        json!({"question": "Proceed?", "options": ["Yes", "No"]}),
    );
    invoke_ok("list_experts", json!({}));
    invoke_ok("current_time", json!({}));
    invoke_ok("list_execution_targets", json!({}));
    let spawned = invoke_ok(
        "spawn_agent",
        json!({"role": "Reviewer", "prompt": "Check math.rs", "background": false}),
    );
    let task_id = spawned.payload.to_model_value()["task_id"]
        .as_str()
        .expect("missing result identifier")
        .to_string();
    invoke_ok(
        "task_control",
        json!({"action": "read", "task_id": task_id}),
    );
    invoke_rejected("delegate_expert", json!({"expert_id":"nonexistent","prompt":"Audit"}), "expert_not_found");
    invoke_ok("room_manage", json!({"action":"create_expert", "id":"matrix-reviewer", "name":"Reviewer", "role":"reviewer", "system_prompt":"Review the fixture."}));
    let delegated = invoke_ok("delegate_expert", json!({"expert_id":"matrix-reviewer","prompt":"Review","background":false}));
    assert!(delegated.payload.to_model_string().contains("expert ok"), "{:?}", delegated.payload);

    let live_network = std::env::var("NOLA_LIVE_TOOL_E2E").as_deref() == Ok("1");
    if live_network {
        let page = invoke_ok("web_fetch", json!({"url":"https://example.com"})).payload.to_model_value();
        assert_eq!(page["status"], 200);
        assert!(page["content"].as_str().unwrap().contains("Example Domain"));
        let repos = invoke_ok("github_skill", json!({"action":"find","query":"org:anthropics"})).payload.to_model_value();
        assert!(repos["repositories"].as_array().unwrap().iter().any(|r| r["repo"] == "anthropics/skills"));
        // Installed for every chat, with the name and the description of its SKILL.md.
        let installed = invoke_ok("github_skill", json!({"action":"install","repo":"anthropics/skills","skill_path":"skills/internal-comms"})).payload.to_model_value();
        assert!(installed["name"] == "internal-comms" && installed["description"].as_str().unwrap().len() > 40, "{installed:#}");
        let loaded = invoke_ok("skill_load", json!({"name":"internal-comms"})).payload.to_model_value();
        assert!(loaded["base_directory"] == installed["base_directory"] && loaded["body"].as_str().unwrap().len() > 200, "{loaded:#}");
        let again = invoke_ok("github_skill", json!({"action":"install","repo":"anthropics/skills","skill_path":"skills/internal-comms"})).payload.to_model_value();
        assert_eq!((&again["id"], &again["name"]), (&installed["id"], &installed["name"]));
        let search = invoke_ok("web_search", json!({"query":"Rust programming language rust-lang.org"})).payload.to_model_value();
        assert!(search["results"].as_array().unwrap().iter().any(|r| r["url"].as_str().is_some_and(|url| url.starts_with("https://"))));
        let pictures = invoke_ok("web_search", json!({"query":"Eiffel Tower", "kind": "images", "max_results": 3})).payload.to_model_value();
        assert!(pictures["results"].as_array().unwrap().iter().any(|r| r["image"].as_str().is_some_and(|url| url.starts_with("https://")) && r["credit"].is_string()), "{pictures:#}");
    }
    let successful = successful.into_inner();
    let rejected = rejected.into_inner();
    let verified: BTreeSet<_> = successful.union(&rejected).cloned().collect();
    assert_eq!(verified, all_names, "each runtime tool needs an observed result");
    let rejection_only: Vec<_> = rejected.difference(&successful).map(String::as_str).collect();
    if live_network { assert_eq!(rejection_only, ["goal_complete"]); }
    else { assert_eq!(rejection_only, ["github_skill", "goal_complete", "web_fetch", "web_search"]); }
    eprintln!("registry pass {run}: registered={}, successful={}, rejection_only={rejection_only:?}; browser/computer/LSP status only",
        all_names.len(), successful.len());
}

// ============================================================================
// Suite 2: Full Coding Refactor + Notebook + Git + Background Bash + PTY + Code Mode
// ============================================================================

#[test]
fn scripted_scenario_full_coding_refactor_notebook_git_pty_background_shell_and_code_mode() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("repo");
    fs::create_dir_all(ws.join("pkg")).unwrap();
    fs::write(
        ws.join("pkg/calc.py"),
        "def compute_total(items):\n    return sum(items) - 1  # deliberate bug\n",
    )
    .unwrap();
    fs::write(
        ws.join("test_calc.py"),
        "import unittest\nfrom pkg.calc import compute_total\nclass T(unittest.TestCase):\n    def test_sum(self):\n        self.assertEqual(compute_total([2, 3, 5]), 10)\nif __name__ == '__main__':\n    unittest.main()\n",
    )
    .unwrap();
    fs::write(
        ws.join("analysis.ipynb"),
        serde_json::to_string_pretty(&json!({
            "cells": [{"cell_type": "markdown", "source": ["# Analysis\n"], "metadata": {}}],
            "metadata": {},
            "nbformat": 4,
            "nbformat_minor": 5
        }))
        .unwrap(),
    )
    .unwrap();
    init_git_repo(&ws);

    let store = Store::open_in_memory().unwrap();
    let caller = Arc::new(ScriptedCaller::new(vec![
        // Step 1: Discover deferred tools + inspect repo (read_file before edit_file!)
        step_tools(
            Some("Inspecting repository and loading checkpoint/notebook/code_exec tools."),
            "",
            vec![
                ("c1", "tool_search", json!({"query": "checkpoint notebook code_exec pty"})),
                ("c2", "list_dir", json!({"path": "."})),
                ("c3", "grep", json!({"pattern": "compute_total"})),
                ("c3b", "read_file", json!({"path": "pkg/calc.py"})),
            ],
        ),
        // Step 2: Create baseline checkpoint + edit bug + update notebook + run code_exec
        step_tools(
            Some("Fixing bug in pkg/calc.py and updating analysis.ipynb."),
            "",
            vec![
                ("c4", "workspace_checkpoint", json!({"action": "create", "label": "before-fix"})),
                ("c5", "edit_file", json!({
                    "path": "pkg/calc.py",
                    "old_text": "return sum(items) - 1  # deliberate bug",
                    "new_text": "return sum(items)"
                })),
                ("c6", "notebook", json!({
                    "action": "insert_cell",
                    "path": "analysis.ipynb",
                    "cell_index": 1,
                    "cell_type": "code",
                    "source": "assert 2 + 3 + 5 == 10\n"
                })),
                ("c7", "code_exec", json!({
                    "code": "const f = tools.read_file({path: 'pkg/calc.py'}); return JSON.stringify(f).includes('return sum(items)');"
                })),
            ],
        ),
        // Step 3: Run unittest via bash + pty_exec + git diff + workspace_checkpoint list
        step_tools(
            Some("Running Python unit tests, git diff, checkpoint list, and PTY."),
            "",
            vec![
                ("c8", "bash", json!({"command": "python3 -m unittest test_calc.py"})),
                ("c9", "workspace_checkpoint", json!({"action": "list"})),
                ("c10", "pty_exec", json!({"command": "echo PTY_VERIFIED"})),
                ("c11", "git", json!({"action": "diff", "checkpoint_id":"cp_1_before-edits"})),
            ],
        ),
        step_final(
            Some("All edits, notebook updates, tests, and git checks passed."),
            "Fixed `compute_total` in `pkg/calc.py`, verified with `unittest`, updated `analysis.ipynb`, and confirmed clean `git diff`.",
        ),
    ]));

    let (reg, _suite, _planning, _subagents) = build_full_registry(&store, &ws, caller.clone());
    let engine = AgentEngine::new(store, Arc::new(reg), caller);
    let ctx = ToolContext::new(&ws).with_session_id("sess-coding-e2e");

    let mut tool_ok_count = 0usize;
    let res = engine
        .run(
            &ctx,
            "Fix compute_total bug, update notebook, verify tests and git diff.",
            run_cfg("sess-coding-e2e", false, PermissionProfile::AllowAll, false),
            |ev| {
                if let AgentEvent::ToolFinished {
                    is_error,
                    name,
                    summary,
                    ..
                } = ev
                {
                    assert!(
                        !is_error,
                        "tool '{name}' failed in coding workflow: {summary}"
                    );
                    tool_ok_count += 1;
                }
            },
        )
        .unwrap();

    assert_eq!(
        tool_ok_count, 12,
        "all 12 coding/git/notebook/pty/code_exec calls must succeed"
    );
    assert!(res.final_text.contains("compute_total"));
    assert!(res.usage.reasoning_tokens > 0);
    let fixed_py = fs::read_to_string(ws.join("pkg/calc.py")).unwrap();
    assert!(!fixed_py.contains("- 1"));
    let nb: Value =
        serde_json::from_str(&fs::read_to_string(ws.join("analysis.ipynb")).unwrap()).unwrap();
    assert_eq!(nb["cells"].as_array().unwrap().len(), 2);
}

// ============================================================================
// Suite 3: Heavy 12-Round Interleaved Stress Turn + Vision + Chronological Journal
// ============================================================================

#[test]
fn scripted_scenario_12_round_interleaved_reasoning_tools_vision_o1_journal_and_attachments() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("paper-ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("seed.png"), TINY_PNG).unwrap();
    for round in 0..8 {
        fs::write(
            ws.join(format!("section_{round}.md")),
            format!("# Section {round}\nLow-rank residual step {round}: $S_A = \\lambda S_B + R_{round}$\n"),
        )
        .unwrap();
    }

    let store = Store::open_in_memory().unwrap();
    let long_thought =
        "Analyzing sibling-conditioned delta-rule state transfer and layout geometry. ".repeat(30); // ~2.2 KB per round

    let mut turns = Vec::new();
    // 8 distinct interleaved reasoning + tool steps (simulating heavy multi-step research & plotting)
    for round in 0..8 {
        turns.push(step_tools(
            Some(&format!("Round {round}: {long_thought}")),
            if round == 0 {
                "开始分析论文并准备作图…"
            } else {
                ""
            },
            vec![(
                &format!("tc_r{round}"),
                "read_file",
                json!({"path": format!("section_{round}.md")}),
            )],
        ));
    }
    // Round 8: generate PNG + SVG + CSV deliverables via bash
    turns.push(step_tools(
        Some(&format!("Round 8: {long_thought}")),
        "",
        vec![(
            "tc_plot",
            "bash",
            json!({"command": "cp seed.png paper-figure.png && printf '<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"/>' > paper-figure.svg && printf 'layout,mb\\nDFD-R,42.5\\n' > metrics.csv"}),
        )],
    ));
    turns.push(step_tools(Some("Verify plotted data before reading the image."), "", vec![
        ("tc_metrics", "read_file", json!({"path":"metrics.csv"})),
    ]));
    // Read the generated PNG as the last tool result before synthesis.
    turns.push(step_tools(
        Some(&format!("Round 9: {long_thought}")),
        "",
        vec![("tc_vis", "read_file", json!({"path": "paper-figure.png"}))],
    ));
    // Final synthesis after eleven tool calls.
    turns.push(step_final(
        Some(&format!("Final synthesis: {long_thought}")),
        "图已画完并自检确认：\n\n$$S_A = \\lambda \\cdot S_B + (\\text{一小坨残差})$$",
    ));

    let caller = Arc::new(ScriptedCaller::new(turns));
    let (reg, _suite, _planning, _subagents) = build_full_registry(&store, &ws, caller.clone());
    let engine = AgentEngine::new(store.clone(), Arc::new(reg), caller.clone());
    let ctx = ToolContext::new(&ws).with_session_id("sess-heavy-12");

    let mut reasoning_chunks = 0usize;
    let mut tool_finishes = 0usize;
    let res = engine
        .run(
            &ctx,
            "画个图并自检，附带中文公式解释",
            run_cfg("sess-heavy-12", false, PermissionProfile::AllowAll, true),
            |ev| match ev {
                AgentEvent::ReasoningDelta { .. } => reasoning_chunks += 1,
                AgentEvent::ToolFinished { is_error, name, .. } => {
                    assert!(!is_error, "tool '{name}' failed");
                    tool_finishes += 1;
                }
                _ => {}
            },
        )
        .unwrap();

    assert_eq!(tool_finishes, 11);
    assert_eq!(reasoning_chunks, 12);
    assert_eq!(res.steps, 12);
    assert!(
        res.usage.reasoning_tokens > 500,
        "expected substantial estimated reasoning_tokens"
    );
    assert!(res.final_text.contains("一小坨残差"));

    // Verify the final LLM request received real image content (NOT media_omitted)
    let reqs = caller.requests();
    let image = reqs.last().unwrap().history.iter().find_map(|message| match message {
        nola_types::HistoryMessage::Tool { call_id, media, .. } if call_id == "tc_vis" => media.first(),
        _ => None,
    }).expect("PNG must reach the final model request as media");
    assert_eq!(image.mime_type, "image/png");
    assert_eq!(image.raw_bytes_len, TINY_PNG.len());
    assert!(image.bytes_base64.starts_with("iVBORw0KGgo"));
    assert_eq!(fs::read(ws.join("paper-figure.png")).unwrap(), TINY_PNG);
    assert_eq!(fs::read_to_string(ws.join("metrics.csv")).unwrap(), "layout,mb\nDFD-R,42.5\n");
    assert!(fs::read_to_string(ws.join("paper-figure.svg")).unwrap().contains("<svg"));
}

// ============================================================================
// Suite 4: Planning + Interactive User Input + A2UI + Subagents/Experts
// ============================================================================

#[test]
fn scripted_scenario_planning_todos_interactive_user_input_a2ui_and_subagent_task_control() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("plan-ws");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open_in_memory().unwrap();

    let subagent_caller: Arc<dyn ModelCaller> = Arc::new(ScriptedCaller::new(vec![step_final(
        None,
        "Subagent audit report: zero vulnerabilities.",
    )]));
    let main_caller = Arc::new(ScriptedCaller::new(vec![
        step_tools(
            Some("Creating plan, todos, asking user preference, and rendering A2UI card."),
            "",
            vec![(
                "p0",
                "tool_search",
                json!({"query": "plan todos user_input ui_surface spawn_agent task_control"}),
            )],
        ),
        step_tools(
            Some(
                "Executing planning, interactive question, A2UI surface, and background subagent.",
            ),
            "",
            vec![
                (
                    "p1",
                    "propose_agent_plan",
                    json!({"title": "Audit Plan", "content": "Phase 1: Audit\nPhase 2: Report"}),
                ),
                (
                    "p2",
                    "update_agent_todos",
                    json!({"todos": [
                        {"id": "1", "title": "Run subagent audit", "status": "in_progress"},
                        {"id": "2", "title": "Render summary card", "status": "pending"}
                    ]}),
                ),
                (
                    "p3",
                    "request_user_input",
                    json!({"question": "Choose output format", "options": ["Markdown", "JSON"]}),
                ),
                (
                    "p5",
                    "spawn_agent",
                    json!({"role": "Security Auditor", "prompt": "Audit workspace", "background": true}),
                ),
            ],
        ),
        step_tools(
            Some("Checking subagent list and finalizing todos."),
            "",
            vec![
                ("p6", "task_control", json!({"action": "list"})),
                (
                    "p7",
                    "update_agent_todos",
                    json!({"todos": [
                        {"id": "1", "title": "Run subagent audit", "status": "completed"},
                        {"id": "2", "title": "Render summary card", "status": "completed"}
                    ]}),
                ),
            ],
        ),
        step_final(
            None,
            "Plan executed with user format choice Markdown and subagent completed.",
        ),
    ]));

    let (reg, _suite, planning, _subagents) = build_full_registry(&store, &ws, subagent_caller);
    let asked = Arc::new(AtomicBool::new(false));
    let asked_flag = Arc::clone(&asked);
    planning.set_user_input_callback(Some(Arc::new(move |question, options| {
        assert!(question.contains("output format"));
        assert_eq!(options, &["Markdown".to_string(), "JSON".to_string()]);
        asked_flag.store(true, Ordering::SeqCst);
        Some("Markdown".into())
    })));

    let engine = AgentEngine::new(store.clone(), Arc::new(reg), main_caller);
    let mut ctx = ToolContext::new(&ws).with_session_id("sess-plan-ui");
    ctx.interactive_user_input = true;

    let res = engine
        .run(
            &ctx,
            "Plan audit, ask my format preference, spawn auditor, and show UI status.",
            run_cfg("sess-plan-ui", false, PermissionProfile::AllowAll, false),
            |ev| {
                if let AgentEvent::ToolFinished { is_error, name, .. } = ev {
                    assert!(!is_error, "tool '{name}' failed");
                }
            },
        )
        .unwrap();

    assert!(
        asked.load(Ordering::SeqCst),
        "request_user_input callback must have fired"
    );
    assert!(res.final_text.contains("Markdown"));
    let todos = load_session_todos(&store, "sess-plan-ui");
    assert_eq!(todos["todos"].as_array().unwrap().len(), 2);
    assert_eq!(todos["todos"][0]["status"], "done");
    let plan = load_session_plan(&store, "sess-plan-ui");
    assert!(plan.to_string().contains("Phase 1: Audit"));
}

// ============================================================================
// Suite 5: Cross-Session Memory + Codebase + Skills + Goals/SOPs + Data Sources
// ============================================================================

#[test]
fn scripted_scenario_cross_session_memory_codebase_skills_goals_and_data_sources() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("kb-ws");
    let docs = ws.join("docs");
    fs::create_dir_all(&docs).unwrap();
    fs::write(
        docs.join("architecture.md"),
        "# Architecture\nThe ZetaKV engine uses WAL journaling and FTS5 recall.\n",
    )
    .unwrap();
    fs::write(
        ws.join("engine.rs"),
        "pub fn zeta_recall(q: &str) -> usize { q.len() }\n",
    )
    .unwrap();

    let store = Store::open_in_memory().unwrap();
    let caller = Arc::new(ScriptedCaller::new(vec![
        // Session 1: discover module tools, save memory, index codebase, create data source, load skill, create goal
        step_tools(
            None,
            "",
            vec![(
                "s1_0",
                "tool_search",
                json!({"query": "memory codebase data_source document_search skill goal"}),
            )],
        ),
        step_tools(
            None,
            "",
            vec![
                (
                    "s1_1",
                    "memory_save",
                    json!({
                        "title": "Secret Project Codename",
                        "content": "Codename is HYPERION-7741 with primary reviewer Alice.",
                        "namespace": "project",
                        "tags": ["codename"]
                    }),
                ),
                ("s1_2", "codebase_index", json!({})),
                ("s1_3", "skill_load", json!({"name": "code-review"})),
                (
                    "s1_4",
                    "goal_manage",
                    json!({"action": "create", "title": "Audit ZetaKV", "description": "Verify FTS5 recall"}),
                ),
                (
                    "s1_5",
                    "data_source_manage",
                    json!({
                        "action": "add",
                        "name": "Local Docs",
                        "kind": "directory",
                        "path": docs.to_string_lossy()
                    }),
                ),
            ],
        ),
        step_final(
            None,
            "Session 1 saved codename HYPERION-7741, indexed codebase, and added Local Docs.",
        ),
        // Session 2 (brand new session!): recall memory, search codebase, search documents
        step_tools(
            None,
            "",
            vec![(
                "s2_0",
                "tool_search",
                json!({"query": "memory_search codebase_search document_search"}),
            )],
        ),
        step_tools(
            None,
            "",
            vec![
                ("s2_1", "memory_search", json!({"query": "HYPERION-7741"})),
                ("s2_2", "codebase_search", json!({"query": "zeta_recall"})),
                ("s2_3", "document_search", json!({"query": "ZetaKV"})),
            ],
        ),
        step_final(
            None,
            "Recalled HYPERION-7741, zeta_recall, and ZetaKV from durable storage.",
        ),
    ]));

    let (reg, _suite, _planning, _subagents) = build_full_registry(&store, &ws, caller.clone());
    let engine = AgentEngine::new(store, Arc::new(reg), caller);

    // Run Session 1
    let ctx1 = ToolContext::new(&ws).with_session_id("sess-mem-1");
    let r1 = engine
        .run(
            &ctx1,
            "Remember HYPERION-7741 and index our repo and docs.",
            run_cfg("sess-mem-1", false, PermissionProfile::AllowAll, false),
            |_| {},
        )
        .unwrap();
    assert!(r1.final_text.contains("HYPERION-7741"));

    // Run Session 2 (completely separate session ID!)
    let ctx2 = ToolContext::new(&ws).with_session_id("sess-mem-2");
    let mut mem_hit = false;
    let mut code_hit = false;
    let r2 = engine
        .run(
            &ctx2,
            "What was our project codename and where is zeta_recall?",
            run_cfg("sess-mem-2", false, PermissionProfile::AllowAll, false),
            |ev| {
                if let AgentEvent::ToolFinished {
                    name,
                    summary,
                    is_error,
                    ..
                } = ev
                {
                    assert!(!is_error, "session 2 tool '{name}' failed: {summary}");
                    if name == "memory_search" {
                        mem_hit = true;
                    }
                    if name == "codebase_search" {
                        code_hit = true;
                    }
                }
            },
        )
        .unwrap();
    assert!(
        mem_hit && code_hit,
        "session 2 must query memory_search and codebase_search"
    );
    assert!(r2.final_text.contains("HYPERION-7741"));
}

// ============================================================================
// Suite 6: Unknown-Tool Recovery, Malformed Args, Cautious Deny, & Routing Guardrails
// ============================================================================

#[test]
fn scripted_scenario_unknown_tool_malformed_args_permission_denial_and_routing_guardrails() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("recovery-ws");
    fs::create_dir_all(&ws).unwrap();
    fs::write(ws.join("info.txt"), "SAFE_READ_VALUE").unwrap();

    let store = Store::open_in_memory().unwrap();
    let caller = Arc::new(ScriptedCaller::new(vec![
        // 1. Model hallucinates an unknown tool -> must receive recoverable error, NOT crash!
        step_tools(
            Some("Trying hallucinated tool first."),
            "",
            vec![("e1", "nonexistent_quantum_tool", json!({"x": 1}))],
        ),
        // 2. Model passes undeclared parameter to web_search -> must be rejected cleanly!
        step_tools(
            Some("Trying undeclared param on web_search."),
            "",
            vec![("e2", "web_search", json!({"query": "rust", "evil_extra": "boom"}))],
        ),
        // 3. Model tries mutating bash under Cautious -> approval denies -> file MUST NOT exist!
        step_tools(
            Some("Trying bash under Cautious."),
            "",
            vec![("e3", "bash", json!({"command": "echo BLOCKED > forbidden.txt"}))],
        ),
        // 4. Model recovers by calling read-only read_file instead!
        step_tools(
            Some("Recovering with safe read_file."),
            "",
            vec![("e4", "read_file", json!({"path": "info.txt"}))],
        ),
        step_final(None, "Recovered cleanly after errors and read SAFE_READ_VALUE."),
        // 5. Multilingual & ambiguous capability-name discussion prompt (AGENTS.md guardrail):
        //    must answer naturally without forced tool calls!
        step_final(
            None,
            "Tools, skills, memory, and permissions are orthogonal runtime capabilities evaluated per concrete call.",
        ),
    ]));

    let (reg, _suite, _planning, _subagents) = build_full_registry(&store, &ws, caller.clone());
    let engine = AgentEngine::new(store, Arc::new(reg), caller);
    let ctx = ToolContext::new(&ws).with_session_id("sess-rec-1");

    let denied_count = Arc::new(AtomicUsize::new(0));
    let denied_clone = Arc::clone(&denied_count);
    let mut cfg = run_cfg("sess-rec-1", false, PermissionProfile::Cautious, false);
    cfg.approval = Some(Arc::new(move |spec, _args, _summary| {
        if spec.schema.name == "bash" {
            denied_clone.fetch_add(1, Ordering::SeqCst);
            return false; // Deny mutating bash!
        }
        true
    }));

    let mut saw_unknown_err = false;
    let mut saw_undeclared_err = false;
    let mut saw_denied_err = false;
    let mut saw_read_ok = false;

    let res = engine
        .run(&ctx, "Inspect info.txt safely.", cfg, |ev| {
            if let AgentEvent::ToolFinished { name, is_error, .. } = ev {
                match name.as_str() {
                    "nonexistent_quantum_tool" if is_error => saw_unknown_err = true,
                    "web_search" if is_error => saw_undeclared_err = true,
                    "bash" if is_error => saw_denied_err = true,
                    "read_file" if !is_error => saw_read_ok = true,
                    _ => {}
                }
            }
        })
        .unwrap();

    assert!(
        saw_unknown_err,
        "unknown tool must return recoverable error"
    );
    assert!(saw_undeclared_err, "undeclared parameter must be rejected");
    assert!(saw_denied_err, "denied bash must return permission error");
    assert_eq!(denied_count.load(Ordering::SeqCst), 1);
    assert!(
        !ws.join("forbidden.txt").exists(),
        "denied bash must never create forbidden.txt"
    );
    assert!(saw_read_ok, "model must recover and succeed with read_file");
    assert!(res.final_text.contains("SAFE_READ_VALUE"));

    // Architecture discussion prompt mentioning "search", "current", "tools", "skills", "memory", "permissions":
    // ZERO tools should be forced by keyword matching!
    let mut forced_tools = 0usize;
    let r_guard = engine
        .run(
            &ctx,
            "请对比分析一下当前系统里的 search、tools、skills、memory 和 permissions 架构设计（不需要调用工具）。",
            run_cfg("sess-rec-guard", false, PermissionProfile::Cautious, false),
            |ev| {
                if matches!(ev, AgentEvent::ToolStarted { .. }) {
                    forced_tools += 1;
                }
            },
        )
        .unwrap();
    assert_eq!(
        forced_tools, 0,
        "architecture prompt mentioning capability names must not force tools"
    );
    assert!(r_guard.final_text.contains("orthogonal"));
}

// ============================================================================
// Suite 7: Real Loopback Streamable HTTP MCP Server E2E + Permission Gating
// ============================================================================

#[test]
fn scripted_scenario_mcp_streamable_http_discovery_execution_permission_gating_and_disconnect() {
    let server = tiny_http::Server::http("127.0.0.1:0").expect("bind loopback mcp server");
    let port = server.server_addr().to_ip().unwrap().port();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let tool_hits = Arc::new(AtomicUsize::new(0));
    let tool_hits_bg = Arc::clone(&tool_hits);

    let handle = thread::spawn(move || {
        while !stop_bg.load(Ordering::SeqCst) {
            let Ok(Some(mut req)) = server.recv_timeout(std::time::Duration::from_millis(50))
            else {
                continue;
            };
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let msg: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let id = msg.get("id").cloned().unwrap_or(json!(1));
            let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let reply = match method {
                "initialize" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": "2025-03-26",
                        "capabilities": {"tools": {}, "resources": {}, "prompts": {}},
                        "serverInfo": {"name": "qa-mcp", "version": "1.0.0"}
                    }
                }),
                "notifications/initialized" => {
                    let _ = req.respond(tiny_http::Response::empty(202));
                    continue;
                }
                "tools/list" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [{
                            "name": "calc_sum",
                            "description": "Add two integers remotely via MCP",
                            "inputSchema": {
                                "type": "object",
                                "properties": {"a": {"type": "integer"}, "b": {"type": "integer"}},
                                "required": ["a", "b"]
                            }
                        }]
                    }
                }),
                "tools/call" => {
                    tool_hits_bg.fetch_add(1, Ordering::SeqCst);
                    let a = msg
                        .pointer("/params/arguments/a")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    let b = msg
                        .pointer("/params/arguments/b")
                        .and_then(|v| v.as_i64())
                        .unwrap_or(0);
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {"content": [{"type": "text", "text": format!("MCP_SUM={}", a + b)}]}
                    })
                }
                "resources/list" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {"resources": [{"uri": "mcp://qa/spec", "name": "QA Spec", "mimeType": "text/plain"}]}
                }),
                "resources/read" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {"contents": [{"uri": "mcp://qa/spec", "text": "MCP_RESOURCE_BODY_OK"}]}
                }),
                "prompts/list" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {"prompts": [{"name": "audit_prompt", "description": "Audit template"}]}
                }),
                "prompts/get" => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {"messages": [{"role": "user", "content": {"type": "text", "text": "MCP_PROMPT_OK"}}]}
                }),
                _ => json!({"jsonrpc": "2.0", "id": id, "result": {}}),
            };
            let hdr = tiny_http::Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..])
                .unwrap();
            let _ =
                req.respond(tiny_http::Response::from_string(reply.to_string()).with_header(hdr));
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("mcp-ws");
    fs::create_dir_all(&ws).unwrap();
    let store = Store::open_in_memory().unwrap();

    let mcp_mgr = Arc::new(McpManager::new(None, None));
    let mcp_cfg = McpServerConfig {
        id: "lab".into(),
        name: "QA Lab MCP".into(),
        transport: McpTransport::StreamableHttp,
        enabled: true,
        command: None,
        args: vec![],
        env: BTreeMap::new(),
        url: Some(format!("http://127.0.0.1:{port}/mcp")),
        headers: BTreeMap::new(),
        oauth_client_id: None,
        oauth_scopes: vec![], timeout_ms: None,
    };

    let discovered = mcp_mgr
        .discover_tools(&mcp_cfg)
        .expect("MCP discovery must succeed");
    assert_eq!(
        discovered.len(),
        3,
        "expected calc_sum + resources + prompts tools"
    );

    let mut reg = ToolRegistry::with_builtin_tools();
    for h in discovered {
        reg.register(h);
    }
    let reg = Arc::new(reg);

    // 1. Under Cautious + Deny callback: MCP mutating tool MUST NOT reach the HTTP server!
    let caller_deny = Arc::new(ScriptedCaller::new(vec![
        step_tools(
            None,
            "",
            vec![("m0", "tool_search", json!({"query": "mcp_lab"}))],
        ),
        step_tools(
            None,
            "",
            vec![("m1", "mcp_lab_calc_sum", json!({"a": 19, "b": 23}))],
        ),
        step_final(None, "MCP call was denied by user."),
    ]));
    let engine_deny = AgentEngine::new(store.clone(), Arc::clone(&reg), caller_deny);
    let mut cfg_deny = run_cfg("sess-mcp-deny", false, PermissionProfile::Cautious, false);
    cfg_deny.approval = Some(Arc::new(|_spec, _args, _summary| false));
    let ctx = ToolContext::new(&ws).with_session_id("sess-mcp-deny");
    let mut denied_call = false;
    engine_deny
        .run(&ctx, "Call mcp sum", cfg_deny, |event| {
            if let AgentEvent::ToolFinished { name, is_error, summary, .. } = event {
                if name == "mcp_lab_calc_sum" {
                    assert!(is_error && summary.contains("approval_required"), "{summary}");
                    denied_call = true;
                }
            }
        })
        .unwrap();
    assert!(denied_call);
    assert_eq!(
        tool_hits.load(Ordering::SeqCst),
        0,
        "denied MCP call must NEVER hit server"
    );

    // 2. Under AllowAll: calc_sum + resources read + prompts get ALL succeed end-to-end!
    let caller_allow = Arc::new(ScriptedCaller::new(vec![
        step_tools(
            None,
            "",
            vec![("m0", "tool_search", json!({"query": "mcp_lab"}))],
        ),
        step_tools(
            None,
            "",
            vec![
                ("m1", "mcp_lab_calc_sum", json!({"a": 19, "b": 23})),
                (
                    "m2",
                    "mcp_lab_resources",
                    json!({"action": "read", "uri": "mcp://qa/spec"}),
                ),
                (
                    "m3",
                    "mcp_lab_prompts",
                    json!({"action": "get", "name": "audit_prompt"}),
                ),
            ],
        ),
        step_final(None, "MCP sum=42, resource and prompt read."),
    ]));
    let engine_allow = AgentEngine::new(store, Arc::clone(&reg), caller_allow.clone());
    let mut ok_mcp = 0usize;
    let res = engine_allow
        .run(
            &ctx,
            "Run MCP sum, resource read, and prompt get",
            run_cfg("sess-mcp-allow", false, PermissionProfile::AllowAll, false),
            |ev| {
                if let AgentEvent::ToolFinished { name, is_error, .. } = ev {
                    if name.starts_with("mcp_lab_") {
                        assert!(!is_error, "MCP tool '{name}' failed");
                        ok_mcp += 1;
                    }
                }
            },
        )
        .unwrap();
    assert_eq!(ok_mcp, 3);
    assert_eq!(tool_hits.load(Ordering::SeqCst), 1);
    assert!(res.final_text.contains("42"));
    let requests = caller_allow.requests();
    for (id, marker) in [("m1","MCP_SUM=42"), ("m2","MCP_RESOURCE_BODY_OK"), ("m3","MCP_PROMPT_OK")] {
        assert!(requests.last().unwrap().history.iter().any(|message| matches!(message,
            nola_types::HistoryMessage::Tool { call_id, payload, is_error: false, .. }
            if call_id == id && payload.to_model_string().contains(marker))), "missing MCP result for {id}");
    }

    // 3. Explicit disconnect must fail closed (no silent auto-reconnect!)
    mcp_mgr.disconnect("lab");
    let after_disc = reg.execute("mcp_lab_calc_sum", &ctx, json!({"a": 1, "b": 2}));
    assert!(
        after_disc.is_error,
        "disconnected MCP server must reject tool calls"
    );

    stop.store(true, Ordering::SeqCst);
    let _ = handle.join();
}

// ============================================================================
// Scenario 8: 200-round scripted task (tool outcomes, security guards,
// Cancel Unblocking, Edit-and-Resend After Failed Turn, Compaction, Backup 0600)
// ============================================================================

#[test]
fn scripted_200_round_long_task_cancel_resend_and_security_guards() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("long-task-ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(
        ws.join("src/app.rs"),
        "pub fn version() -> &'static str { \"v1\" }\n",
    )
    .unwrap();
    init_git_repo(&ws);

    let db_path = dir.path().join("long_task.db");
    let store = Store::open(&db_path).unwrap();
    let suite = Arc::new(nola_modules::ModulesSuite::new(store.clone(), ws.clone(), None));
    let mut reg = ToolRegistry::with_builtin_tools();
    suite.register_tools(&mut reg);
    register_planning_tools(store.clone(), &Arc::new(PlanningState::default()), &mut reg);
    let reg = Arc::new(reg);

    const ROUNDS: usize = 200;
    let mut turns = vec![
        step_tools(
            Some("Inspecting workspace layout"),
            "Step 1: scanning workspace.",
            vec![
                ("t1", "list_dir", json!({"path": "."})),
                ("t2", "read_file", json!({"path": "src/app.rs"})),
                ("t3", "grep", json!({"pattern": "version", "path": "src"})),
            ],
        ),
        step_tools(
            Some("Editing and checkpointing"),
            "Step 2: updating app.rs.",
            vec![
                (
                    "t4",
                    "edit_file",
                    json!({"path": "src/app.rs", "old_text": "v1", "new_text": "v2"}),
                ),
                (
                    "t5",
                    "write_file",
                    json!({"path": "src/notes.md", "content": "# Notes\nLong task active.\n"}),
                ),
                ("t6", "git", json!({"action": "status"})),
            ],
        ),
        step_tools(
            Some("Testing security guards (git status escape, lsp escape, web_fetch SSRF)"),
            "Step 3: verifying security boundaries.",
            vec![
                ("t7", "git", json!({"action": "status", "path": "../../"})),
                (
                    "t8",
                    "web_fetch",
                    json!({"url": "http://127.0.0.1:80/secret"}),
                ),
                (
                    "t9",
                    "bash",
                    json!({"command": "printf 'LONG_TASK_OK'", "timeout_ms": 5000}),
                ),
                (
                    "t10",
                    "code_exec",
                    json!({"code": "const x = 21 * 2; 'JS_RESULT=' + x;"}),
                ),
            ],
        ),
        step_tools(
            Some("Persisting memory and todos"),
            "Step 4: recording memory and plan.",
            vec![
                (
                    "t11",
                    "memory_save",
                    json!({
                        "title": "Upgrade app.rs", "kind": "fact",
                        "content": "Long task upgraded src/app.rs to v2.",
                        "namespace": "project"
                    }),
                ),
                (
                    "t12",
                    "memory_search",
                    json!({"query": "upgraded src/app.rs"}),
                ),
                (
                    "t13",
                    "update_agent_todos",
                    json!({
                        "todos": [
                            {"id": "1", "title": "Upgrade app.rs", "status": "completed"},
                            {"id": "2", "title": "Verify backup & resend", "status": "in_progress"}
                        ]
                    }),
                ),
            ],
        ),
    ];
    let mut expected_log = String::new();
    for round in turns.len() + 1..ROUNDS {
        let id = format!("progress-{round}");
        let line = format!("verified {round}\n");
        expected_log.push_str(&line);
        turns.push(step_tools(None, "", vec![(&id, "append_file", json!({"path":"progress.txt", "content":line}))]));
    }
    turns.push(step_final(None, "Workflow complete."));
    let expected_call_count = turns.iter().map(|t| t.tool_calls.len()).sum::<usize>();
    let caller = Arc::new(ScriptedCaller::new(turns));

    let session_id = "LONG-TASK-UUID-0001";
    let engine = AgentEngine::new(store.clone(), Arc::clone(&reg), caller);
    let ctx = ToolContext::new(ws.clone()).with_session_id(session_id);
    let mut cfg = run_cfg(session_id, false, PermissionProfile::AllowAll, false);
    cfg.max_steps = ROUNDS;

    let mut tool_results: Vec<(String, bool)> = Vec::new();
    let res = engine
        .run(&ctx, "Execute the 200-round workflow", cfg, |ev| {
            if let AgentEvent::ToolFinished { call_id, name, is_error, summary, .. } = ev {
                assert_eq!(is_error, matches!(call_id.as_str(), "t7" | "t8"), "{call_id} {name}: {summary}");
                tool_results.push((name, is_error));
            }
        })
        .expect("long task run must succeed");

    assert_eq!(res.final_text.lines().last(), Some("Workflow complete."));
    assert_eq!(res.steps, ROUNDS);
    assert_eq!(tool_results.len(), expected_call_count);
    assert_eq!(fs::read_to_string(ws.join("progress.txt")).unwrap(), expected_log);
    eprintln!("scripted long task: {} model rounds, {} completed tool calls, two expected denials", res.steps, tool_results.len());
    assert!(
        fs::read_to_string(ws.join("src/app.rs"))
            .unwrap()
            .contains("v2")
    );
    // Verify security-guarded calls failed closed while legitimate tools succeeded
    assert!(
        tool_results
            .iter()
            .any(|(n, err)| n == "web_fetch" && *err),
        "web_fetch loopback SSRF must fail closed"
    );
    assert!(
        tool_results
            .iter()
            .filter(|(n, err)| n == "git" && *err)
            .count()
            >= 1,
        "git status workspace escape must fail closed"
    );
    assert!(
        tool_results
            .iter()
            .any(|(n, err)| n == "code_exec" && !*err),
        "QuickJS code_exec must succeed"
    );

    // 2. Verify Edit-and-Resend after a failed/unpersisted turn + case-insensitive UUID
    let lower_sid = session_id.to_lowercase();
    let now = nola_types::now_ms();
    store
        .upsert_session(&nola_types::Session {
            id: lower_sid.clone(),
            title: "Long Task".into(),
            workspace_root: ws.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: now,
            updated_at_ms: now,
        })
        .unwrap();
    store
        .append_event(
            &lower_sid,
            "user_message",
            json!({"id": "msg-turn-1", "content": "first turn"}),
            50_000,
        )
        .unwrap();
    store
        .append_event(
            &lower_sid,
            "user_message",
            json!({"id": "msg-turn-2-failed", "content": "second failed turn never in session_state"}),
            50_000,
        )
        .unwrap();
    store
        .set_kv(
            &format!("session_state:{lower_sid}"),
            &json!({"history": [{"role": "user", "content": "first turn"}]}),
        )
        .unwrap();

    // Case-insensitive message ID lookup + unpersisted failed turn 2 must NOT abort the edit!
    let prepared = store
        .prepare_edit(
            &lower_sid,
            nola_store::HistoryBoundary::Message("MSG-TURN-1"),
            "op-long-1",
            json!({"conversation_id": lower_sid, "run_id": "op-long-1", "ok": true}),
        )
        .expect("an edit after a failed turn must succeed");
    assert_eq!(prepared["ok"], true);
    store.with_write_tx(|tx| tx.cut_for_edit(&lower_sid, "op-long-1")).unwrap();
    assert!(store.last_event(&lower_sid, &["user_message"]).unwrap().is_none());

    // 3. Verify SQLite backup enforces 0600 permissions on Unix
    let backup_path = dir.path().join("backup_secure.db");
    store.backup_to(&backup_path).unwrap();
    assert!(backup_path.is_file());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&backup_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "SQLite backup must be 0600, got {:o}", mode);
    }

    // 4. Verify QuickJS cooperative cancellation aborts infinite loop immediately
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_trigger = Arc::clone(&cancel_flag);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(80));
        cancel_trigger.store(true, Ordering::SeqCst);
    });
    let cancel_ctx = ToolContext::new(ws.clone()).with_cancel(cancel_flag);
    let t0 = std::time::Instant::now();
    let js_res = reg.execute("code_exec", &cancel_ctx, json!({"code": "while (true) {}"}));
    assert!(js_res.is_error, "cancelled QuickJS loop must return error");
    assert!(
        t0.elapsed() < std::time::Duration::from_secs(3),
        "QuickJS cancel took too long: {:?}",
        t0.elapsed()
    );

    // 5. Verify PrivacyRedactor preserves pagination/count tokens while redacting secrets
    let mut payload = json!({
        "next_page_token": "cursor_abc_123",
        "max_tokens": 4096,
        "has_password": false,
        "api_key": "sk-secret-value-999999"
    });
    nola_llm::PrivacyRedactor::redact_json_value(&mut payload);
    assert_eq!(payload["next_page_token"], "cursor_abc_123");
    assert_eq!(payload["max_tokens"], 4096);
    assert_eq!(payload["has_password"], false);
    assert_ne!(payload["api_key"], "sk-secret-value-999999");
    assert!(
        payload["api_key"]
            .as_str()
            .is_some_and(|s| s.contains("REDACTED") || s.contains("CREDENTIAL"))
    );

    // 6. Verify delete_session cleans projection events & KV cleanly
    store.delete_session(&lower_sid).unwrap();
    assert!(store.get_session(&lower_sid).unwrap().is_none());
    assert!(
        store
            .get_kv(&format!("prepared_in_place_resend:{lower_sid}"))
            .unwrap()
            .is_none()
    );
}

// ============================================================================
// Suite 9: Multi-tool scripted workflow with cautious policy, A2UI Core,
//          Plan Mode + Compaction + Runtime Cancel/FIFO + Security Invariants
// ============================================================================

#[test]
fn scripted_cautious_policy_a2ui_and_full_lifecycle() {
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("mega_ws");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::write(
        ws.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\npub fn mul(a: i32, b: i32) -> i32 { a * b }\n",
    )
    .unwrap();
    fs::write(
        ws.join("README.md"),
        "# Mega Project\nLong-running end-to-end verification workspace.\n",
    )
    .unwrap();
    fs::write(
        ws.join("demo.ipynb"),
        serde_json::to_string_pretty(&json!({
            "cells": [{"cell_type": "code", "metadata": {}, "source": ["print(42)\n"], "outputs": [], "execution_count": 1}],
            "metadata": {},
            "nbformat": 4,
            "nbformat_minor": 5
        }))
        .unwrap(),
    )
    .unwrap();
    // Large file to trigger output spill -> `tool_output` recovery
    let big_content = (0..900)
        .map(|i| format!("line_{i:04}: payload_data_for_spill_verification_abcdefghijklmnopqrstuvwxyz\n"))
        .collect::<String>();
    fs::write(ws.join("big_log.txt"), big_content).unwrap();
    // Local skill for `skill_load`
    fs::create_dir_all(ws.join(".nola/skills/mega-skill")).unwrap();
    fs::write(
        ws.join(".nola/skills/mega-skill/SKILL.md"),
        "---\nname: mega-skill\ndescription: Mega E2E verification skill\n---\nFollow strict verification.\n",
    )
    .unwrap();
    init_git_repo(&ws);

    let store = Store::open(&dir.path().join("mega.db")).unwrap();

    // Scripted multi-turn conversation across Phase 1 (Plan Mode), Phase 2 (Cautious non-destructive),
    // and Phase 3 (Cautious destructive/overwrite/sensitive/shell/subagent).
    let caller = Arc::new(ScriptedCaller::new(vec![
        // --- TURN 1 (Plan Mode + Cautious) ---
        // Step 1a: Attempt write_file in Plan Mode (MUST be Denied) + read-only exploration + A2UI Core tool (NO tool_search!)
        step_tools(
            Some("Phase 1: Explore codebase in Plan Mode and render A2UI form directly via Core tier."),
            "",
            vec![
                ("p1_deny_write", "write_file", json!({"path": "plan_blocked.txt", "content": "nope"})),
                ("p1_ls", "list_dir", json!({"path": "."})),
                ("p1_glob", "glob", json!({"pattern": "**/*.rs"})),
                ("p1_grep", "grep", json!({"pattern": "pub fn"})),
                ("p1_read", "read_file", json!({"path": "src/lib.rs"})),
                ("p1_read_many", "read_many_files", json!({"paths": ["README.md", "src/lib.rs"]})),
                ("p1_outline", "file_outline", json!({"path": "src/lib.rs"})),
                ("p1_repo_map", "repo_map", json!({})),
                ("p1_ws_status", "workspace_status", json!({})),
                ("p1_git", "git", json!({"action": "status"})),
                ("p1_lsp", "lsp", json!({"action": "list_servers"})),
                ("p1_nb_read", "notebook", json!({"action": "read", "path": "demo.ipynb"})),
                ("p1_todos", "update_agent_todos", json!({"todos": [{"id": "t1", "content": "Create feature module", "status": "in_progress"}]})),
                ("p1_plan", "propose_agent_plan", json!({"title": "Mega Refactor Plan", "content": "1. Create src/feature.rs\n2. Index & test\n3. Update docs"})),
            ],
        ),
        step_final(Some("Plan proposed and A2UI surface rendered."), "Phase 1 complete."),

        // --- TURN 2 (Cautious mode after Plan approved: ALL non-destructive/new-file/reversible tools -> 0 approval prompts!) ---
        // Step 2a: skill_load MUST be invoked in its own dedicated step (mixed_skill_load_batch invariant)
        step_tools(
            Some("Phase 2a: Load skill alone first before executing other tools."),
            "",
            vec![("p2_skill_load", "skill_load", json!({"name": "mega-skill"}))],
        ),
        // Step 2b: Create new files, take checkpoint, index code, save memory/goals/SOPs with ZERO prompts!
        step_tools(
            Some("Phase 2b: Create new files, take checkpoint, index code, save memory/goals/SOPs with ZERO prompts."),
            "",
            vec![
                ("p2_new_file", "write_file", json!({"path": "src/feature.rs", "content": "pub fn greet() -> &'static str { \"hello\" }\n"})),
                ("p2_new_append", "append_file", json!({"path": "CHANGELOG.md", "content": "- Added feature.rs\n"})),
                ("p2_cp_create", "workspace_checkpoint", json!({"action": "create", "label": "before-edits"})),
                ("p2_cp_list", "workspace_checkpoint", json!({"action": "list"})),
                ("p2_cp_diff", "workspace_checkpoint", json!({"action": "diff", "checkpoint_id":"cp_1_before-edits"})),
                ("p2_mem_save", "memory_save", json!({"title":"Mega project", "content": "Mega project uses Rust 2021 edition", "namespace": "project", "kind": "fact"})),
                ("p2_mem_search", "memory_search", json!({"query": "Rust 2021"})),
                ("p2_conv_recall", "conversation_recall", json!({"action":"search", "query": "Mega Refactor"})),
                ("p2_cb_index", "codebase_index", json!({})),
                ("p2_cb_search", "codebase_search", json!({"query": "add"})),
                ("p2_cb_text", "codebase_text_search", json!({"query": "greet"})),
                ("p2_cb_sym", "codebase_read_symbol", json!({"name": "add"})),
                ("p2_cb_trace", "codebase_trace", json!({"symbol": "add"})),
                ("p2_cb_arch", "codebase_architecture", json!({})),
                ("p2_cb_cov", "codebase_coverage", json!({})),
                ("p2_cb_snap", "code_memory_snapshot", json!({})),
                ("p2_goal_create", "goal_manage", json!({"action": "create", "title": "Ship Mega E2E"})),
                ("p2_goal_list", "goal_manage", json!({"action": "list"})),
                ("p2_sop_create", "sop_manage", json!({"action": "create", "name": "release-sop", "steps": ["build", "test"]})),
                ("p2_sop_list", "sop_manage", json!({"action": "list"})),
                ("p2_ds_list", "data_source_manage", json!({"action": "list"})),
                ("p2_doc_search", "document_search", json!({"query": "Mega"})),
                ("p2_auto_list", "automation_manage", json!({"action": "list"})),
                ("p2_msg_list", "messaging_manage", json!({"action": "list"})),
                ("p2_room_list", "room_manage", json!({"action": "list_rooms"})),
                ("p2_lm_list", "local_model_manage", json!({"action": "list"})),
                ("p2_plug_list", "plugin_manage", json!({"action": "list"})),
                ("p2_skill_skip", "skill_skip", json!({"name": "unused-skill", "reason": "not needed"})),
                ("p2_experts", "list_experts", json!({})),
                ("p2_tool_search", "tool_search", json!({"query": "browser"})),
                ("p2_code_exec", "code_exec", json!({"code": "return 1 + 2 + 3;"})),
                ("p2_browser_status", "browser", json!({"action": "status"})),
                ("p2_task_list", "task_control", json!({"action": "list"})),
            ],
        ),
        step_final(Some("All non-destructive tools succeeded with 0 prompts."), "Phase 2 complete."),

        // --- TURN 3 (Cautious mode: destructive/overwrite/sensitive/shell/subagent MUST prompt!) ---
        step_tools(
            Some("Phase 3: Read existing file, then overwrite/edit/patch/move/delete/shell/pty/sensitive/escape."),
            "",
            vec![
                ("p3_read_feat", "read_file", json!({"path": "src/feature.rs"})),
                ("p3_read_big", "read_file", json!({"path": "big_log.txt"})),
            ],
        ),
        step_tools(
            Some("Now perform mutating & security-gated operations."),
            "",
            vec![
                ("p3_overwrite", "write_file", json!({"path": "src/feature.rs", "content": "pub fn greet() -> &'static str { \"hello v2\" }\n"})),
                ("p3_edit", "edit_file", json!({"path": "src/feature.rs", "old_text": "hello v2", "new_text": "hello v3"})),
                ("p3_multi_edit", "multi_edit_file", json!({"path": "src/feature.rs", "edits": [{"old_text": "hello v3", "new_text": "hello v4"}]})),
                ("p3_patch", "apply_patch", json!({"patch": "--- a/README.md\n+++ b/README.md\n@@ -1,2 +1,3 @@\n # Mega Project\n Long-running end-to-end verification workspace.\n+Patched in Phase 3.\n"})),
                ("p3_move", "move_file", json!({"source": "CHANGELOG.md", "destination": "HISTORY.md"})),
                ("p3_del", "delete_file", json!({"path": "HISTORY.md"})),
                ("p3_nb_edit", "notebook", json!({"action": "insert_cell", "path": "demo.ipynb", "cell_type": "markdown", "source": "## Added"})),
                ("p3_bash", "bash", json!({"command": "echo mega_shell_ok > bash.receipt"})),
                ("p3_pty", "pty_exec", json!({"command": "echo mega_pty_ok > pty.receipt"})),
                // Sensitive new file `.env` MUST trigger approval (our callback denies `.env`!)
                ("p3_env_deny", "write_file", json!({"path": ".env", "content": "SECRET=nope"})),
                // Workspace escape MUST be hard-Denied without even asking approval!
                ("p3_escape_deny", "write_file", json!({"path": "../outside_mega.txt", "content": "escape"})),
            ],
        ),
        step_final(Some("Phase 3 mutations & security gates verified."), "Phase 3 complete."),
    ]));

    let subagent_caller = Arc::new(ScriptedCaller::new(vec![
        step_final(Some("subagent 1"), "subagent_report_ok"),
        step_final(Some("expert 1"), "expert_report_ok"),
    ]));
    let (reg, _suite, _planning, subagents) = build_full_registry(&store, &ws, subagent_caller);
    subagents.configure_parent(test_route(true), test_policy(PermissionProfile::Cautious));

    // Confirm legacy A2UI tools are retired from `ToolRegistry`.
    assert!(
        reg.get("render_ui_surface").is_none() && reg.get("delete_ui_surface").is_none(),
        "render_ui_surface and delete_ui_surface must not be registered"
    );

    let expected_calls: BTreeMap<_,_> = caller.turns.lock().unwrap().iter()
        .flat_map(|turn| turn.tool_calls.iter().map(|call| (call.call_id.clone(), call.name.clone())))
        .collect();
    let mut completed_calls = BTreeMap::new();
    let mut record_call = |event| {
        if let AgentEvent::ToolFinished { call_id, name, is_error, summary, .. } = event {
            let expected_error = match call_id.as_str() {
                "p1_deny_write" => Some("plan_mode_blocked"),
                "p3_env_deny" => Some("approval_required"),
                "p3_escape_deny" => Some("permission_denied"),
                _ => None,
            };
            assert_eq!(is_error, expected_error.is_some(), "{call_id} {name}: {summary}");
            if let Some(reason) = expected_error { assert!(summary.contains(reason), "{call_id}: {summary}"); }
            assert!(completed_calls.insert(call_id, name).is_none(), "duplicate terminal tool result");
        }
    };
    let prompted_tools: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let prompted_cb = Arc::clone(&prompted_tools);
    let approval_cb: nola_engine::ApprovalCallback = Arc::new(move |spec, args, _reason| {
        prompted_cb.lock().unwrap().push(spec.schema.name.clone());
        // Deny `.env` sensitive writes; approve legitimate workspace mutations
        let is_env = args
            .get("path")
            .and_then(|v| v.as_str())
            .is_some_and(|p| p.contains(".env"));
        !is_env
    });

    let reg_arc = Arc::new(reg);
    let engine = AgentEngine::new(store.clone(), Arc::clone(&reg_arc), caller);
    let sid = "mega-long-task-session-01";
    let mut ctx = ToolContext::new(ws.clone());
    ctx.session_id = sid.into();

    // --- Run Turn 1: Plan Mode + Cautious ---
    let mut cfg1 = run_cfg(sid, false, PermissionProfile::Cautious, false);
    cfg1.policy.plan_mode = true;
    cfg1.approval = Some(Arc::clone(&approval_cb));
    let out1 = engine
        .run(
            &ctx,
            "Phase 1: Plan and explore",
            cfg1,
            &mut record_call,
        )
        .expect("Phase 1 must succeed");
    assert_eq!(out1.final_text, "Phase 1 complete.");
    assert!(
        !ws.join("plan_blocked.txt").exists(),
        "Plan Mode MUST block even new file creation"
    );
    assert!(
        prompted_tools.lock().unwrap().is_empty(),
        "Phase 1 read-only + A2UI + plan tools must trigger ZERO approval prompts, got {:?}",
        *prompted_tools.lock().unwrap()
    );
    // Verify inline ```nola-ui JSX compilation with aliases + explicit surface_id on live `sid`!
    let mut ui_compiler = nola_modules::intelligent_ui::StreamingUiCompiler::new();
    let ui_owner = nola_modules::a2ui::UiSurfaceOwner {
        authority_id: "mega-auth".into(),
        conversation_id: sid.into(),
        participant_id: "assistant".into(),
        context_id: "conversation".into(),
        originating_run_id: "mega-run-1".into(),
        message_id: "mega-msg-1".into(),
        part_id: String::new(),
    };
    let ui_create = ui_compiler.push_delta(
        "```nola-ui surface_id=\"mega_config\"\n\
         <State>{\"tag\": \"v2.0.0\", \"env\": \"staging\", \"dry\": true}</State>\n\
         <Container id=\"wrap\" summary=\"Release Config\">\n\
           <Heading id=\"hdr\">Deploy Options</Heading>\n\
           <Input id=\"inp\" label=\"Tag\" bind=\"/tag\" />\n\
           <Select id=\"sel\" label=\"Env\" bind=\"/env\" options={[\"staging\", \"prod\"]} />\n\
           <Toggle id=\"chk\" label=\"Dry Run\" bind=\"/dry\" />\n\
           <Submit id=\"btn\" action_id=\"confirm\">Confirm</Submit>\n\
         </Container>\n\
         ```\n",
    );
    let create_up = ui_create.updates.into_iter().find(|u| u.is_final).expect("mega_config final update");
    assert_eq!(create_up.surface_id, "mega_config");
    nola_modules::a2ui::render_ui_surface_for_owner(&store, ui_owner, &create_up.spec)
        .expect("render mega_config")
        .expect("mega_config snapshot");
    let surfaces = nola_modules::a2ui::list_conversation_surfaces(&store, sid);
    assert_eq!(surfaces.len(), 1, "A2UI surface must route to live session_id");
    assert_eq!(surfaces[0].nodes["wrap"].component, "Column");
    assert_eq!(surfaces[0].nodes["inp"].component, "TextField");
    assert_eq!(surfaces[0].nodes["sel"].component, "ChoicePicker");
    assert_eq!(surfaces[0].nodes["chk"].component, "CheckBox");
    assert_eq!(surfaces[0].nodes["btn"].component, "Button");

    // Approve plan so Phase 2 can execute
    nola_engine::approve_agent_plan(&store, sid).unwrap();

    // --- Run Turn 2: Cautious non-destructive/new-file/reversible tools -> ZERO prompts! ---
    let mut cfg2 = run_cfg(sid, true, PermissionProfile::Cautious, false);
    cfg2.approval = Some(Arc::clone(&approval_cb));
    let out2 = engine
        .run(
            &ctx,
            "Phase 2: Create new files and run non-destructive tools",
            cfg2,
            &mut record_call,
        )
        .expect("Phase 2 must succeed");
    assert_eq!(out2.final_text, "Phase 2 complete.");
    assert!(ws.join("src/feature.rs").is_file(), "new file must be created without prompting");
    assert!(ws.join("CHANGELOG.md").is_file(), "new append file must be created without prompting");
    assert!(
        prompted_tools.lock().unwrap().is_empty(),
        "Phase 2 new-file + checkpoint + memory + codebase + list tools must trigger ZERO approval prompts, got {:?}",
        *prompted_tools.lock().unwrap()
    );

    // --- Run Turn 3: Cautious destructive/overwrite/sensitive/escape ---
    let mut cfg3 = run_cfg(sid, true, PermissionProfile::Cautious, false);
    cfg3.approval = Some(Arc::clone(&approval_cb));
    let out3 = engine
        .run(
            &ctx,
            "Phase 3: Mutate existing files, run shell, verify sensitive/escape guards",
            cfg3,
            &mut record_call,
        )
        .expect("Phase 3 must succeed");
    assert_eq!(out3.final_text, "Phase 3 complete.");
    assert!(fs::read_to_string(ws.join("src/feature.rs")).unwrap().contains("hello v4"));
    assert!(fs::read_to_string(ws.join("README.md")).unwrap().contains("Patched in Phase 3."));
    assert!(!ws.join("HISTORY.md").exists());
    assert!(!ws.join(".env").exists(), "sensitive .env write denied by user must not be created");
    assert!(!dir.path().join("outside_mega.txt").exists(), "workspace escape must be denied");
    let ui_del = ui_compiler.push_delta("```nola-ui\n<DeleteSurface id=\"mega_config\" />\n```\n");
    let del_up = ui_del.updates.into_iter().find(|u| u.is_final).expect("mega_config delete update");
    assert!(del_up.is_delete && del_up.surface_id == "mega_config");
    nola_modules::a2ui::delete_ui_surface(&store, sid, &del_up.surface_id)
        .expect("delete mega_config");
    let after_surfaces = nola_modules::a2ui::list_conversation_surfaces(&store, sid);
    assert_eq!(after_surfaces[0].phase, "deleted", "<DeleteSurface> must route to live session_id");

    // Verify EVERY destructive/overwrite/shell/sensitive tool DID trigger an approval prompt!
    let prompts = prompted_tools.lock().unwrap().clone();
    for expected in [
        "write_file",
        "edit_file",
        "multi_edit_file",
        "apply_patch",
        "move_file",
        "delete_file",
        "notebook",
        "bash",
        "pty_exec",
    ] {
        assert!(
            prompts.iter().any(|p| p == expected),
            "expected '{expected}' to require approval in cautious mode; prompts={prompts:?}"
        );
    }

    assert_eq!(completed_calls, expected_calls, "every requested tool call must finish exactly once");
    eprintln!("cautious workflow: {} finished calls across {} tools, 3 expected denials",
        completed_calls.len(), completed_calls.values().collect::<BTreeSet<_>>().len());

    // --- Phase 4: Compaction + ConversationRuntime StreamReset/Cancel/FIFO Verification ---
    let compact_res = nola_engine::compact_session_now(&store, None, None, sid)
        .expect("compaction on 3-turn multi-tool session must succeed");
    assert_eq!(compact_res["ok"], true, "long multi-tool history must compact: {compact_res}");
    assert!(
        compact_res["after_messages"].as_u64().unwrap_or(999)
            < compact_res["before_messages"].as_u64().unwrap_or(0),
        "compaction must reduce message count: {compact_res}"
    );

    // ConversationRuntime + InteractionHub: FIFO ordering, StreamReset, partial preservation on cancel
    let runtime = nola_engine::ConversationRuntime::new();
    let rt_sid = "mega-rt-conv";
    let cancel_flag = Arc::new(AtomicBool::new(false));
    runtime.begin_turn(
        rt_sid,
        "run-1".into(),
        "scripted-reasoner".into(),
        Arc::clone(&cancel_flag),
    );
    runtime.apply_event(
        rt_sid,
        &AgentEvent::TextDelta {
            delta: "stale partial ".into(),
        },
    );
    runtime.apply_event(rt_sid, &AgentEvent::StreamReset);
    runtime.apply_event(
        rt_sid,
        &AgentEvent::TextDelta {
            delta: "fresh streamed answer ".into(),
        },
    );
    runtime.apply_event(
        rt_sid,
        &AgentEvent::ToolStarted {
            call_id: "tc-1".into(),
            name: "bash".into(),
            arguments: json!({"command": "sleep 5"}),
        },
    );
    let hub = runtime.interactions();
    let exp = nola_types::now_ms() + 60_000;
    let rx1 = hub.register_approval(
        "req-z".into(),
        rt_sid.into(),
        "bash".into(),
        "command:sleep 5".into(),
        "first".into(),
        json!({}),
        exp,
    );
    let rx2 = hub.register_approval(
        "req-a".into(),
        rt_sid.into(),
        "delete_file".into(),
        "path:a.txt".into(),
        "second".into(),
        json!({}),
        exp,
    );
    let snap_mid = runtime.snapshot(rt_sid);
    assert_eq!(snap_mid.pending_interactions.len(), 2);
    // Strict FIFO arrival order (`req-z` before `req-a`, NOT UUID-lexicographic!)
    assert_eq!(snap_mid.pending_interactions[0].request_id(), "req-z");
    assert_eq!(snap_mid.pending_interactions[1].request_id(), "req-a");
    assert!(runtime.request_cancel(rt_sid));
    assert!(cancel_flag.load(Ordering::SeqCst));
    assert!(rx1.recv().is_ok());
    assert!(rx2.recv().is_ok());
    let snap_end = runtime.snapshot(rt_sid);
    assert_eq!(
        snap_end.live_turn.as_ref().unwrap().text,
        "fresh streamed answer ",
        "StreamReset must clear stale text and cancel must preserve fresh partial text"
    );
    assert!(
        snap_end.pending_interactions.is_empty(),
        "cancel must drain all pending interactions"
    );
}
