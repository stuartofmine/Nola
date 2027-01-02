// SPDX-License-Identifier: AGPL-3.0-only
//! Real-environment stress tests for local multi-subagent clusters (`SubagentManager`,
//! `ClusterBus`, `ClusterBlackboard`, nested recursion depth & tool narrowing, cascade
//! cancellation, worktree hygiene) and saved Expert personas / parallel Agent Rooms
//! (`RoomRuntime`, legacy tool alias SSOT, local->cloud privacy disclosure boundary).

use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nola_engine::{
    register_subagent_tools, EffectivePolicy, HookRunner, HttpModelCaller, ModelCaller,
    ParentSessionConfig, SubagentManager, TaskStatus,
};
use nola_modules::rooms_peers::{deactivate_participant, join_room, RoomInput, RoomRuntime};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_tools::{SourceReader, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    now_ms, AgentRoom, CapabilityDomain, DataTrustTier, GenerationParams, ModelCapabilities,
    ModelProtocol, ModelRouteConfig, PermissionProfile, Session, ToolExecutionResult, ToolSchema,
    ToolSpec, ToolTier,
};
use serde_json::{json, Value};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=E2E", "-c", "user.email=e2e@example.org"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("README.md"), "# Local Multi-Subagent E2E\n").unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/shared.rs"), "pub fn ver() -> u32 { 1 }\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", "init"]);
}

/// Real local OpenAI-compatible HTTP server driven by a request-router closure.
fn start_http_model(handler: impl Fn(Value) -> Value + Send + Sync + 'static) -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", server.server_addr().to_ip().unwrap());
    let handler = Arc::new(handler);
    std::thread::spawn(move || {
        for mut req in server.incoming_requests() {
            let mut body = String::new();
            let _ = req.as_reader().read_to_string(&mut body);
            let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
            let h = Arc::clone(&handler);
            std::thread::spawn(move || {
                let reply = h(parsed);
                let ct = tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap();
                let _ = req.respond(tiny_http::Response::from_string(reply.to_string()).with_header(ct));
            });
        }
    });
    endpoint
}

fn openai_tool_call(call_id: &str, name: &str, args: Value) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "message": {
                "role": "assistant",
                "content": "",
                "tool_calls": [{
                    "id": call_id,
                    "type": "function",
                    "function": {"name": name, "arguments": args.to_string()}
                }]
            },
            "finish_reason": "tool_calls"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 5}
    })
}

fn openai_text(text: &str) -> Value {
    json!({
        "choices": [{
            "index": 0,
            "message": {"role": "assistant", "content": text},
            "finish_reason": "stop"
        }],
        "usage": {"prompt_tokens": 5, "completion_tokens": 5}
    })
}

fn route_for(endpoint: &str, conn_id: &str, model: &str, tier: DataTrustTier) -> ModelRouteConfig {
    ModelRouteConfig {
        connection_id: conn_id.into(),
        endpoint: endpoint.into(),
        protocol: ModelProtocol::OpenAiChat,
        model: model.into(),
        api_key: "test-key".into(),
        context_window: 32_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(1024),
        temperature: Some(0.0),
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: None,
        headers: Default::default(),
        data_tier: Some(tier),
        generation: GenerationParams::default(),
    }
}

fn user_text(req: &Value) -> String {
    req["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"] == "user")
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn tool_results(req: &Value) -> Vec<String> {
    req["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"] == "tool")
        .filter_map(|m| m["content"].as_str().map(ToOwned::to_owned))
        .collect()
}

fn system_text(req: &Value) -> String {
    req["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["role"] == "system")
        .filter_map(|m| m["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

struct ProbeContextTool {
    observed: Arc<Mutex<Vec<Value>>>,
}

impl SourceReader for ProbeContextTool {
    fn permits(&self, _session: &str, _cloud: bool, _result: Option<(&Value, &Value)>) -> bool {
        true
    }
}

impl ToolHandler for ProbeContextTool {
    fn source_reader(&self) -> Option<&dyn SourceReader> {
        Some(self)
    }

    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "probe_ctx".into(),
                description: "Inspect the exact runtime ToolContext delivered to this agent.".into(),
                parameters: json!({"type": "object", "properties": {}, "required": []}),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::FilesRead,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, _args: Value) -> ToolExecutionResult {
        let report = json!({
            "session_id": ctx.session_id,
            "discloses_externally": ctx.model_discloses_externally(),
            "workspace": ctx.workspace_root.display().to_string(),
        });
        self.observed.lock().unwrap().push(report.clone());
        ToolExecutionResult::ok_structured(report, "Probed context")
    }
}

/// Complex multi-subagent cluster test:
/// - 3 parallel background subagents share a parent-namespaced custom `cluster_id` (`sprint-1`)
/// - 2 workers race on `cluster_blackboard(claim_paths)` -> strictly 1 wins & 1 gets conflict
/// - Winner writes versioned CAS entry on blackboard, edits its own worktree, broadcasts P2P message
/// - Observer worker receives broadcast via `agent_message(wait)`, leaves its worktree untouched -> auto-cleaned
/// - Cross-conversation isolation prevents another session from reading/stopping tasks
/// - `forget_deleted_parent` cleans all scoped sub-cluster messages & blackboard entries
#[test]
fn real_parallel_subagent_cluster_blackboard_p2p_and_worktree_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let store = Store::open(&temp.path().join("nola.db")).unwrap();

    let claim_winners = Arc::new(AtomicUsize::new(0));
    let claim_conflicts = Arc::new(AtomicUsize::new(0));
    let winners_ref = Arc::clone(&claim_winners);
    let conflicts_ref = Arc::clone(&claim_conflicts);
    let race_start = Arc::new(std::sync::Barrier::new(2));
    let race_after_claim = Arc::new(std::sync::Barrier::new(2));

    let endpoint = start_http_model(move |req| {
        let prompt = user_text(&req);
        let tools = tool_results(&req);
        let step = tools.len();
        if prompt.contains("ROLE=RACER") {
            match step {
                0 => {
                    // Synchronize both racers so they contend on `claim_paths` at the exact same instant.
                    race_start.wait();
                    openai_tool_call("c0", "cluster_blackboard", json!({"action": "claim_paths", "paths": ["src/shared.rs"], "ttl_ms": 60000}))
                }
                1 => {
                    // Wait until BOTH racers have finished their `claim_paths` call before either exits/releases!
                    race_after_claim.wait();
                    let claimed_ok = tools[0].contains("\"ok\":true") || tools[0].contains("\"ok\": true");
                    if claimed_ok {
                        winners_ref.fetch_add(1, Ordering::SeqCst);
                        openai_tool_call("c1", "cluster_blackboard", json!({"action": "set", "key": "handoff", "value": {"owner": "winner", "ver": 2}, "expected_version": 0}))
                    } else {
                        conflicts_ref.fetch_add(1, Ordering::SeqCst);
                        openai_text("RACER_CONFLICT_BACKOFF")
                    }
                }
                2 => openai_tool_call("c2", "write_file", json!({"path": "src/racer_output.rs", "content": "pub fn ver() -> u32 { 2 }\n"})),
                3 => openai_tool_call("c3", "agent_message", json!({"action": "broadcast", "kind": "handoff", "body": "shared.rs updated to v2"})),
                _ => openai_text("RACER_WON_AND_BROADCAST"),
            }
        } else if prompt.contains("ROLE=LISTENER") {
            match step {
                0 => openai_tool_call("l0", "agent_message", json!({"action": "wait", "timeout_ms": 15000})),
                1 => openai_tool_call("l1", "cluster_blackboard", json!({"action": "get", "key": "handoff"})),
                _ => openai_text(&format!("LISTENER_GOT: {} | {}", tools[0], tools[1])),
            }
        } else {
            openai_text("OK")
        }
    });

    let route = route_for(&endpoint, "local", "worker-model", DataTrustTier::LocalTrusted);
    let caller: Arc<dyn ModelCaller> = Arc::new(HttpModelCaller::new(30).unwrap());
    let mgr = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let parent_sid = "conv_cluster_parent";
    store.upsert_session(&Session {
        id: parent_sid.into(),
        title: "Cluster Parent".into(),
        workspace_root: repo.display().to_string(),
        model_connection: Some("local".into()),
        model_id: Some("worker-model".into()),
        created_at_ms: now_ms(),
        updated_at_ms: now_ms(),
    }).unwrap();

    let policy = EffectivePolicy {
        profile: PermissionProfile::AllowAll,
        workspace_trusted: true,
        network_allowed: true,
        rules: Vec::new(),
        plan_mode: false,
        read_only: false,
        domain_ask_patterns: Vec::new(),
    };
    let inbox = Arc::new(Mutex::new(Vec::<String>::new()));
    mgr.set_parent_inbox_for(parent_sid, Arc::clone(&inbox));
    mgr.configure_parent_for(
        parent_sid,
        ParentSessionConfig {
            route: route.clone(),
            policy: policy.clone(),
            hooks: HookRunner::default(),
            parent_cancel: None,
            approval_callback: None,
            tool_factory: None,
            caller: Some(Arc::clone(&caller)),
        },
    );

    let mut reg = ToolRegistry::with_builtin_tools();
    register_subagent_tools(&mgr, &mut reg);
    let spawn_tool = reg.get("spawn_agent").unwrap();
    let control_tool = reg.get("task_control").unwrap();

    let mut parent_ctx = ToolContext::new(&repo).with_session_id(parent_sid);
    parent_ctx.permission_profile = PermissionProfile::AllowAll;
    parent_ctx.network_allowed = true;

    // Spawn 3 background workers in custom cluster "sprint-1" with isolated worktrees.
    let spawn = |role: &str, prompt: &str| -> Value {
        let res = spawn_tool.execute(
            &parent_ctx,
            json!({
                "role": role,
                "prompt": prompt,
                "background": true,
                "worktree": true,
                "cluster_id": "sprint-1"
            }),
        );
        assert!(!res.is_error, "{role} spawn failed: {}", res.payload.to_model_value());
        res.payload.to_model_value()
    };
    let s_listener = spawn("Listener", "ROLE=LISTENER wait for handoff and read blackboard");
    let s_racer1 = spawn("Racer1", "ROLE=RACER claim src/shared.rs and update it");
    let s_racer2 = spawn("Racer2", "ROLE=RACER claim src/shared.rs and update it");

    let expected_cluster = format!("cluster_{parent_sid}:sprint-1");
    for s in [&s_listener, &s_racer1, &s_racer2] {
        assert_eq!(s["cluster_id"], json!(expected_cluster), "custom cluster_id must be parent-namespaced: {s}");
    }
    let ids = vec![
        s_listener["task_id"].as_str().unwrap().to_owned(),
        s_racer1["task_id"].as_str().unwrap().to_owned(),
        s_racer2["task_id"].as_str().unwrap().to_owned(),
    ];

    // Another unrelated conversation MUST NOT read or stop these tasks!
    let other_ctx = ToolContext::new(&repo).with_session_id("conv_unrelated_intruder");
    let denied = control_tool.execute(&other_ctx, json!({"action": "read", "task_id": ids[0]}));
    assert!(denied.is_error && denied.payload.to_model_value().to_string().contains("unknown task"), "cross-session read must fail: {}", denied.payload.to_model_value());

    // Wait for all 3 parallel subagents via task_control(action="wait", wait_mode="all").
    let waited = control_tool.execute(&parent_ctx, json!({"action": "wait", "task_ids": ids, "wait_mode": "all", "wait_ms": 30000}));
    assert!(!waited.is_error, "wait failed: {}", waited.payload.to_model_value());
    let tasks = waited.payload.to_model_value()["tasks"].as_array().unwrap().clone();
    assert_eq!(tasks.len(), 3);
    for t in &tasks {
        assert_eq!(t["status"], "completed", "subagent failed: {t:#}");
    }

    // Exactly 1 racer won the path claim & modified its worktree; the other backed off & released its untouched worktree.
    assert_eq!(claim_winners.load(Ordering::SeqCst), 1, "exactly 1 racer must win claim_paths");
    assert_eq!(claim_conflicts.load(Ordering::SeqCst), 1, "exactly 1 racer must receive claim conflict");

    let listener = tasks.iter().find(|t| t["role"] == "Listener").unwrap();
    assert!(listener["output"].as_str().unwrap().contains("shared.rs updated to v2"), "listener missed P2P broadcast: {listener:#}");
    assert!(listener["output"].as_str().unwrap().contains("\"ver\":2") || listener["output"].as_str().unwrap().contains("\"ver\": 2"), "listener missed blackboard entry: {listener:#}");
    assert!(listener["worktree_path"].is_null(), "untouched listener worktree must auto-release: {listener:#}");

    let racers: Vec<&Value> = tasks.iter().filter(|t| t["role"].as_str().unwrap().starts_with("Racer")).collect();
    let kept_wts: Vec<&str> = racers.iter().filter_map(|r| r["worktree_path"].as_str()).collect();
    assert_eq!(kept_wts.len(), 1, "only winning racer's modified worktree should remain: {racers:#?}");
    assert_eq!(
        std::fs::read_to_string(Path::new(kept_wts[0]).join("src/racer_output.rs")).unwrap(),
        "pub fn ver() -> u32 { 2 }\n"
    );

    // Path claim must have been auto-released on worker exit, so a new claim succeeds immediately.
    let reclaim = mgr.cluster_blackboard().claim_paths(&expected_cluster, &["src/shared.rs".into()], "post_check", Some(5000)).unwrap();
    assert!(reclaim.conflicts.is_empty() && reclaim.claimed == vec!["src/shared.rs"], "finished worker leaked path claim: {reclaim:?}");

    // Parent reactive inbox received all 3 background completion notifications.
    assert_eq!(inbox.lock().unwrap().len(), 3, "parent inbox must receive all 3 completion notices");

    // Deleting parent cleans up all scoped sub-cluster messages & blackboard entries!
    mgr.forget_deleted_parent(parent_sid);
    assert!(mgr.cluster_blackboard().list(&expected_cluster, "").unwrap().is_empty(), "sub-cluster blackboard entries were not cleaned on parent delete");
    assert!(mgr.cluster_bus().poll_unread(&expected_cluster, "any", false).is_empty(), "sub-cluster messages were not cleaned on parent delete");
}

/// Nested subagent recursion depth cap, non-escalating tool narrowing, and cascade cancellation:
/// - Lead (depth=0, max_depth=2, allowed_tools=[read_file, spawn_agent, task_control]) spawns Grandchild (depth=1)
///   requesting [read_file, bash] -> Grandchild only receives [read_file], cannot run bash, cannot spawn depth=2!
/// - Slow nested subtree (parent -> mid -> leaf) cancelled via `stop_all_for_parent` stops BOTH mid and leaf cleanly!
#[test]
fn real_nested_subagent_depth_cap_tool_narrowing_and_cascade_cancel_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let store = Store::open(&temp.path().join("nola.db")).unwrap();

    let slow_leaf_started = Arc::new(AtomicBool::new(false));
    let leaf_flag = Arc::clone(&slow_leaf_started);

    let endpoint = start_http_model(move |req| {
        let prompt = user_text(&req);
        let tools = tool_results(&req);
        let step = tools.len();
        let advertised: Vec<String> = req["tools"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| t.pointer("/function/name").and_then(Value::as_str).map(ToOwned::to_owned))
            .collect();

        if prompt.contains("ROLE=LEAD") {
            match step {
                0 => openai_tool_call("s0", "spawn_agent", json!({
                    "role": "Grandchild",
                    "prompt": "ROLE=GRANDCHILD inspect tools and try escalation",
                    "allowed_tools": ["read_file", "bash", "spawn_agent"]
                })),
                _ => openai_text(&format!("LEAD_SAW: {}", tools[0])),
            }
        } else if prompt.contains("ROLE=GRANDCHILD") {
            // Report exact advertised tools so we can assert bash & spawn_agent are absent!
            openai_text(&format!("GRANDCHILD_TOOLS={}", advertised.join(",")))
        } else if prompt.contains("ROLE=SLOW_MID") {
            match step {
                0 => openai_tool_call("m0", "spawn_agent", json!({
                    "role": "SlowLeaf",
                    "prompt": "ROLE=SLOW_LEAF sleep forever",
                    "background": false
                })),
                _ => openai_text("MID_DONE"),
            }
        } else if prompt.contains("ROLE=SLOW_LEAF") {
            leaf_flag.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_secs(15));
            openai_text("LEAF_DONE")
        } else {
            openai_text("OK")
        }
    });

    let route = route_for(&endpoint, "local", "worker-model", DataTrustTier::LocalTrusted);
    let caller: Arc<dyn ModelCaller> = Arc::new(HttpModelCaller::new(30).unwrap());
    let mgr = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let parent_sid = "conv_nested_parent";
    let policy = EffectivePolicy {
        profile: PermissionProfile::AllowAll,
        workspace_trusted: true,
        network_allowed: true,
        rules: Vec::new(),
        plan_mode: false,
        read_only: false,
        domain_ask_patterns: Vec::new(),
    };
    mgr.configure_parent_for(
        parent_sid,
        ParentSessionConfig {
            route,
            policy,
            hooks: HookRunner::default(),
            parent_cancel: None,
            approval_callback: None,
            tool_factory: None,
            caller: Some(Arc::clone(&caller)),
        },
    );

    let mut reg = ToolRegistry::with_builtin_tools();
    register_subagent_tools(&mgr, &mut reg);
    let spawn_tool = reg.get("spawn_agent").unwrap();
    let mut parent_ctx = ToolContext::new(&repo).with_session_id(parent_sid);
    parent_ctx.permission_profile = PermissionProfile::AllowAll;
    parent_ctx.network_allowed = true;

    // 1. Nested tool narrowing & depth cap enforcement
    let lead_res = spawn_tool.execute(
        &parent_ctx,
        json!({
            "role": "Lead",
            "prompt": "ROLE=LEAD spawn grandchild with escalated tools",
            "allowed_tools": ["read_file", "spawn_agent", "task_control"],
            "max_depth": 2
        }),
    );
    assert!(!lead_res.is_error, "lead failed: {}", lead_res.payload.to_model_value());
    let lead_out = lead_res.payload.to_model_value()["output"].as_str().unwrap().to_owned();
    assert!(lead_out.contains("GRANDCHILD_TOOLS="), "{lead_out}");
    assert!(lead_out.contains("read_file"), "grandchild should retain read_file: {lead_out}");
    assert!(!lead_out.contains("bash"), "grandchild escalated to bash!: {lead_out}");
    assert!(!lead_out.contains("spawn_agent"), "grandchild at depth 1 (max_depth 2) must NOT get spawn_agent!: {lead_out}");

    // 2. Cascade cancellation of nested subtree (parent -> SlowMid -> SlowLeaf)
    let mid_res = spawn_tool.execute(
        &parent_ctx,
        json!({
            "role": "SlowMid",
            "prompt": "ROLE=SLOW_MID launch slow leaf",
            "background": true,
            "max_depth": 2
        }),
    );
    assert!(!mid_res.is_error, "slow mid spawn failed: {}", mid_res.payload.to_model_value());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !slow_leaf_started.load(Ordering::SeqCst) {
        assert!(Instant::now() < deadline, "SlowLeaf never started");
        std::thread::sleep(Duration::from_millis(30));
    }

    let stopped_count = mgr.stop_all_for_parent(parent_sid);
    assert!(stopped_count >= 2, "cascade cancel must stop both mid and leaf, got {stopped_count}");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let all = mgr.list_for_parent(parent_sid);
        let mid_and_leaf: Vec<_> = all.iter().filter(|t| t.role == "SlowMid" || t.role == "SlowLeaf").collect();
        if mid_and_leaf.len() == 2 && mid_and_leaf.iter().all(|t| t.status == TaskStatus::Stopped) {
            break;
        }
        assert!(Instant::now() < deadline, "subtree did not transition to Stopped: {mid_and_leaf:#?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Saved Experts + Parallel AgentRoom stress test:
/// - Legacy tool aliases (`run_shell` -> `bash`, `git_diff` -> `git`) work identically via `delegate_expert` AND `RoomRuntime`
/// - Local-model parent delegating to a Cloud-model expert (both via `delegate_expert` AND `RoomRuntime`) MUST mark
///   `ctx.model_discloses_externally() == true` (never falsely inheriting parent's `false`!), and Room Experts MUST
///   receive non-empty per-expert `session_id` (`{room_session}:{expert_id}`)
/// - Parallel AgentRoom fan-out (`std::thread::scope`), `@mention` targeting, deactivate/rejoin, and disabled-expert rejection
#[test]
fn real_expert_legacy_alias_cloud_disclosure_privacy_and_room_fanout_e2e() {
    let temp = tempfile::tempdir().unwrap();
    let repo = temp.path().join("repo");
    init_repo(&repo);
    let store = Store::open(&temp.path().join("nola.db")).unwrap();

    let local_endpoint = start_http_model(|req| {
        let sys = system_text(&req);
        let tools = tool_results(&req);
        let step = tools.len();
        if sys.contains("ExpLegacy") {
            match step {
                0 => openai_tool_call("a0", "bash", json!({"command": "echo LEGACY_ALIAS_BASH_OK"})),
                1 => openai_tool_call("a1", "probe_ctx", json!({})),
                _ => openai_text(&format!("LEGACY_DONE: {}", tools.join(" | "))),
            }
        } else {
            openai_text("LOCAL_DEFAULT")
        }
    });
    let cloud_endpoint = start_http_model(|req| {
        let tools = tool_results(&req);
        if tools.is_empty() {
            openai_tool_call("c0", "probe_ctx", json!({}))
        } else {
            openai_text(&format!("CLOUD_EXPERT_DONE: {}", tools[0]))
        }
    });

    // Save model config in SQLite so `expert_route("cloud_conn:gpt-5")` resolves the cloud route!
    let local_route = route_for(&local_endpoint, "local_conn", "local-qwen", DataTrustTier::LocalTrusted);
    let cloud_route = route_for(&cloud_endpoint, "cloud_conn", "gpt-5", DataTrustTier::ControlledCloud);

    // Custom ModelCaller wrapping real HttpModelCaller that resolves `cloud_conn:gpt-5` -> cloud_route
    // and enforces `discloses_externally` based on `route.data_tier != LocalTrusted`.
    struct DualTierCaller {
        inner: HttpModelCaller,
        cloud_route: ModelRouteConfig,
    }
    impl ModelCaller for DualTierCaller {
        fn discloses_externally(&self, route: &ModelRouteConfig) -> bool {
            route.connection_id != "local_conn"
                || route.data_tier.is_some_and(|tier| tier != DataTrustTier::LocalTrusted)
        }
        fn call(
            &self,
            route: &ModelRouteConfig,
            req: &nola_types::StructuredModelRequest,
            stream: bool,
            on_delta: &mut dyn FnMut(nola_types::ModelStreamDelta),
        ) -> Result<nola_types::NormalizedModelResponse, nola_llm::LlmError> {
            self.inner.call(route, req, stream, on_delta)
        }
        fn expert_route(&self, _store: &Store, base: &ModelRouteConfig, selection: &str) -> Result<ModelRouteConfig, String> {
            if selection == "cloud_conn:gpt-5" {
                Ok(self.cloud_route.clone())
            } else {
                Ok(base.clone())
            }
        }
    }

    let caller: Arc<dyn ModelCaller> = Arc::new(DualTierCaller {
        inner: HttpModelCaller::new(30).unwrap(),
        cloud_route: cloud_route.clone(),
    });

    let suite = Arc::new(ModulesSuite::new(store.clone(), repo.clone(), Some(temp.path().to_path_buf())));
    // Save 3 experts: ExpLegacy (legacy aliases), ExpCloud (cloud override), ExpDisabled (disabled)
    suite.save_expert("exp-legacy", &json!({
        "name": "ExpLegacy",
        "role": "coder",
        "system_prompt": "You are ExpLegacy.",
        "allowed_tools": ["run_shell", "git_diff", "probe_ctx"]
    }), "coder").unwrap();
    suite.save_expert("exp-cloud", &json!({
        "name": "ExpCloud",
        "role": "reviewer",
        "system_prompt": "You are ExpCloud.",
        "model_override": "cloud_conn:gpt-5",
        "allowed_tools": ["probe_ctx"]
    }), "reviewer").unwrap();
    suite.save_expert("exp-disabled", &json!({
        "name": "ExpDisabled",
        "role": "archived",
        "availability": "disabled",
        "system_prompt": "Disabled."
    }), "archived").unwrap();

    let observed = Arc::new(Mutex::new(Vec::<Value>::new()));
    let obs_factory = Arc::clone(&observed);
    let tool_factory = Arc::new(move |_ws: &Path| {
        let mut r = ToolRegistry::with_builtin_tools();
        r.register(Arc::new(ProbeContextTool { observed: Arc::clone(&obs_factory) }));
        r
    });

    let mgr = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
    let parent_sid = "conv_local_parent";
    let policy = EffectivePolicy {
        profile: PermissionProfile::AllowAll,
        workspace_trusted: true,
        network_allowed: true,
        rules: Vec::new(),
        plan_mode: false,
        read_only: false,
        domain_ask_patterns: Vec::new(),
    };
    mgr.configure_parent_for(
        parent_sid,
        ParentSessionConfig {
            route: local_route.clone(),
            policy: policy.clone(),
            hooks: HookRunner::default(),
            parent_cancel: None,
            approval_callback: None,
            tool_factory: Some(tool_factory),
            caller: Some(Arc::clone(&caller)),
        },
    );

    let mut parent_reg = ToolRegistry::with_builtin_tools();
    register_subagent_tools(&mgr, &mut parent_reg);
    let delegate_tool = parent_reg.get("delegate_expert").unwrap();
    // Parent explicitly runs on verified LOCAL model (discloses_externally = false).
    let mut parent_ctx = ToolContext::new(&repo)
        .with_session_id(parent_sid)
        .with_route_disclosure(|| false);
    parent_ctx.permission_profile = PermissionProfile::AllowAll;
    parent_ctx.network_allowed = true;

    // A. ExpLegacy via delegate_expert: `run_shell` alias MUST normalize to `bash` and execute!
    let leg_res = delegate_tool.execute(&parent_ctx, json!({"expert_name": "ExpLegacy", "prompt": "Run bash check"}));
    assert!(!leg_res.is_error, "ExpLegacy delegate failed: {}", leg_res.payload.to_model_value());
    let leg_out = leg_res.payload.to_model_value()["output"].as_str().unwrap().to_owned();
    assert!(leg_out.contains("LEGACY_ALIAS_BASH_OK"), "legacy run_shell alias did not execute bash: {leg_out}");
    let leg_probe = observed.lock().unwrap().last().cloned().unwrap();
    assert_eq!(leg_probe["discloses_externally"], json!(false), "local->local expert should remain local: {leg_probe}");

    // B. ExpCloud via delegate_expert from LOCAL parent: MUST report discloses_externally == true!
    let cld_res = delegate_tool.execute(&parent_ctx, json!({"expert_name": "ExpCloud", "prompt": "Review code"}));
    assert!(!cld_res.is_error, "ExpCloud delegate failed: {}", cld_res.payload.to_model_value());
    let cld_probe = observed.lock().unwrap().last().cloned().unwrap();
    assert_eq!(cld_probe["discloses_externally"], json!(true), "CRITICAL: local parent -> cloud expert MUST disclose externally!: {cld_probe}");
    assert!(cld_probe["session_id"].as_str().unwrap().starts_with("sub_task_"), "{cld_probe}");

    // C. Disabled expert MUST be rejected!
    let dis_res = delegate_tool.execute(&parent_ctx, json!({"expert_name": "ExpDisabled", "prompt": "Hi"}));
    assert!(dis_res.is_error && dis_res.payload.to_model_value().to_string().contains("disabled"), "disabled expert must fail: {}", dis_res.payload.to_model_value());

    // D. Parallel AgentRoom fan-out + Room Expert session_id & cloud-disclosure boundary!
    observed.lock().unwrap().clear();
    let room_id = "room_e2e_parallel";
    let room_session = "conv_room_e2e";
    let room = AgentRoom {
        id: room_id.into(),
        name: "Parallel Review Room".into(),
        workspace_root: repo.display().to_string(),
        participant_expert_ids: Vec::new(),
        session_id: room_session.into(),
        created_at_ms: now_ms(),
        updated_at_ms: now_ms(),
    };
    store.put_module_record("agent_room", room_id, &room).unwrap();
    join_room(&store, room_id, "exp-legacy").unwrap();
    join_room(&store, room_id, "exp-cloud").unwrap();

    // Provide probe_ctx via delegable source reader registry so room experts can call it.
    let mut readers = ToolRegistry::default();
    readers.register(Arc::new(ProbeContextTool { observed: Arc::clone(&observed) }));

    let replies = RoomRuntime::deliver_with_sources(
        &suite,
        Arc::clone(&caller),
        local_route.clone(),
        policy.clone(),
        room_id,
        RoomInput::Addressed { text: "Please both analyze", to: None },
        true,
        Arc::new(AtomicBool::new(false)),
        Some((room_session, &readers)),
    ).unwrap();
    assert_eq!(replies.len(), 2, "parallel room fan-out should return 2 replies: {replies:#?}");
    assert!(replies.iter().all(|r| r["status"] == "completed"), "{replies:#?}");

    // Verify Room Experts got DISTINCT non-empty session_ids AND accurate local vs cloud disclosure!
    let probes = observed.lock().unwrap().clone();
    assert_eq!(probes.len(), 2, "expected 2 room expert context probes: {probes:#?}");
    let legacy_room_probe = probes.iter().find(|p| p["session_id"] == format!("{room_session}:exp-legacy")).expect("missing ExpLegacy room session_id");
    let cloud_room_probe = probes.iter().find(|p| p["session_id"] == format!("{room_session}:exp-cloud")).expect("missing ExpCloud room session_id");
    assert_eq!(legacy_room_probe["discloses_externally"], json!(false), "{legacy_room_probe}");
    assert_eq!(cloud_room_probe["discloses_externally"], json!(true), "CRITICAL: cloud expert in local room MUST disclose externally!: {cloud_room_probe}");

    // E. @mention routes strictly to ExpLegacy
    let mention_replies = RoomRuntime::send_message(&suite, Arc::clone(&caller), local_route.clone(), policy.clone(), room_id, "@ExpLegacy check this").unwrap();
    assert_eq!(mention_replies.len(), 1);
    assert_eq!(mention_replies[0]["expert_id"], "exp-legacy");

    // F. Deactivate ExpCloud -> room broadcast skips it, explicit Selected targeting it fails cleanly
    deactivate_participant(&store, room_id, "exp-cloud").unwrap();
    let after_deact = RoomRuntime::send_message(&suite, Arc::clone(&caller), local_route.clone(), policy.clone(), room_id, "Broadcast after deactivate").unwrap();
    assert_eq!(after_deact.len(), 1);
    assert_eq!(after_deact[0]["expert_id"], "exp-legacy");

    let sel_err = RoomRuntime::deliver(
        &suite,
        Arc::clone(&caller),
        local_route,
        policy,
        room_id,
        RoomInput::Selected { text: "Direct to deactivated", expert_ids: &["exp-cloud".into()], media: &[] },
        true,
        Arc::new(AtomicBool::new(false)),
    ).unwrap_err();
    assert!(sel_err.contains("exp-cloud"), "deactivated expert selection must fail: {sel_err}");
}
