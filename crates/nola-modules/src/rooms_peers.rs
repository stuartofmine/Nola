// SPDX-License-Identifier: Apache-2.0
//! AgentRoom, ExpertPeer personas, built-in role templates, participant lifecycle,
//! parallel multi-expert fan-out (`std::thread::scope`), and SSRF-safe remote peer delegation.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Duration;

use nola_engine::{
    AgentEngine, AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner, ModelCaller,
};
use nola_store::{Store, DEFAULT_MAX_EVENTS_PER_SCOPE};
use nola_tools::web::resolve_and_validate_public_url;
use nola_tools::{path_within_workspace, SandboxMode, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, AgentRoom, CapabilityDomain, ExpertPeer, FrozenSystemBlock, HostCapabilities,
    ModelRouteConfig, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier,
};
use serde_json::{json, Value};

use crate::ModulesSuite;

pub const KIND_EXPERT: &str = "expert_peer";
pub const KIND_ROOM: &str = "agent_room";
pub const KIND_ROOM_PARTICIPANTS: &str = "room_participant_state";
const MAX_REMOTE_PEER_RESPONSE_BYTES: u64 = 2 * 1024 * 1024;

impl ModulesSuite {
    /// Apply one expert edit and advance its directory revision in the same transaction.
    pub fn save_expert(&self, id: &str, payload: &Value, default_role: &str) -> Result<Value, (&'static str, String)> {
        let input = payload.get("input").unwrap_or(payload);
        let field = |key: &str| input.get(key).or_else(|| payload.get(key));
        self.store.with_write_tx(|tx| {
            let previous: Option<Value> = tx.get_module_record(KIND_EXPERT, id)?;
            let directory = tx.get_kv("agent_directory_revision")?.and_then(|v| v.as_i64()).unwrap_or(0);
            let revision = previous.as_ref().map_or(0, |row| row["revision"].as_i64().unwrap_or(1));
            for (key, actual) in [("expected_directory_revision", directory), ("expected_agent_revision", revision)] {
                if let Some(value) = field(key).filter(|value| !value.is_null()) {
                    let Some(expected) = value.as_u64() else {
                        return Ok(Err(("invalid_argument", format!("{key} must be a nonnegative integer"))));
                    };
                    if i64::try_from(expected) != Ok(actual) {
                        return Ok(Err(("revision_conflict", format!("{key}: expected {expected}, actual {actual}"))));
                    }
                }
            }
            let mut record = previous.unwrap_or_else(|| json!({
                "id": id, "name": "Expert", "role": default_role, "system_prompt": "",
                "model_override": null, "allowed_tools": [], "availability": "active", "updated_at_ms": 0
            }));
            // A malformed saved record must surface an error before any change is written.
            let _: ExpertPeer = serde_json::from_value(record.clone())?;
            let object = record.as_object_mut().ok_or_else(|| {
                nola_store::StoreError::Other(format!("expert record '{id}' must be an object"))
            })?;
            for key in ["name", "role", "availability"] {
                if let Some(value) = field(key).and_then(Value::as_str) {
                    object.insert(key.into(), json!(value));
                }
            }
            for key in ["description", "color"] {
                if let Some(value) = field(key) {
                    if let Some(text) = value.as_str() {
                        object.insert(key.into(), json!(text));
                    } else if value.is_null() {
                        object.remove(key);
                    }
                }
            }

            let old_defaults = object.remove("defaults").unwrap_or_else(|| json!({}));
            let incoming = field("defaults").and_then(Value::as_object);
            let mut defaults = incoming.cloned().or_else(|| old_defaults.as_object().cloned()).unwrap_or_default();
            let explicit_model = field("model_override").or_else(|| field("modelOverride"));
            let model = if let Some(value) = explicit_model {
                value.as_str()
            } else if incoming.is_some() && (defaults.contains_key("modelSelectionID") || old_defaults.get("modelSelectionID").is_some()) {
                defaults.get("modelSelectionID").and_then(Value::as_str)
            } else {
                object.get("model_override").and_then(Value::as_str)
                    .or_else(|| defaults.get("modelSelectionID").and_then(Value::as_str))
            };
            let model = model.map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
            object.insert("model_override".into(), json!(model));
            if let Some(model) = model {
                defaults.insert("modelSelectionID".into(), json!(model));
            } else {
                defaults.remove("modelSelectionID");
            }

            // A native editor submits a complete defaults object. Removing a previously
            // mirrored field clears both representations; a top-level patch still wins.
            let mirrored = |key: &str, default_key: &str| {
                field(key)
                    .or_else(|| incoming.and_then(|values| values.get(default_key)))
                    .or_else(|| {
                        if incoming.is_some() && old_defaults.get(default_key).is_some() {
                            None
                        } else {
                            old_defaults.get(default_key).or_else(|| object.get(key))
                        }
                    })
            };
            let prompt = mirrored("system_prompt", "systemPrompt")
                .and_then(Value::as_str).unwrap_or("").to_owned();
            let tools = mirrored("allowed_tools", "allowedTools").and_then(Value::as_array)
                .into_iter().flatten().filter_map(Value::as_str).map(str::trim)
                .filter(|s| !s.is_empty()).map(str::to_owned).collect::<Vec<_>>();
            if field("system_prompt").is_some() || !prompt.is_empty() {
                defaults.insert("systemPrompt".into(), json!(prompt));
            }
            if field("allowed_tools").is_some() || !tools.is_empty() {
                defaults.insert("allowedTools".into(), json!(tools));
            }
            object.insert("system_prompt".into(), json!(prompt));
            object.insert("allowed_tools".into(), json!(tools));
            object.insert("defaults".into(), Value::Object(defaults));
            object.insert("revision".into(), json!(revision + 1));
            object.insert("updated_at_ms".into(), json!(now_ms()));
            tx.put_module_record(KIND_EXPERT, id, &record)?;
            tx.set_kv("agent_directory_revision", &json!(directory + 1))?;
            Ok(Ok(record))
        }).map_err(|error| ("storage_error", error.to_string()))?
    }
}

/// Seven built-in expert role templates (`architect`, `reviewer`, `debugger`,
/// `researcher`, `writer`, `planner`, `security`) for AgentRoom / CLI / Web UI.
pub fn built_in_role_templates() -> Vec<Value> {
    vec![
        json!({
            "id": "architect",
            "name": "System Architect",
            "role": "architect",
            "description": "Designs clean module boundaries, data flows, and resilient interfaces.",
            "system_prompt": "You are a principal software architect. Focus on clean boundaries, minimal coupling, clear invariants, and concrete trade-off analysis.",
            "suggested_tools": ["codebase_search", "codebase_read_symbol", "read_file", "grep"]
        }),
        json!({
            "id": "reviewer",
            "name": "Code Reviewer",
            "role": "reviewer",
            "description": "Audits diffs for correctness, regressions, edge cases, and maintainability.",
            "system_prompt": "You are a rigorous code reviewer. Identify bugs, missing edge-case handling, concurrency hazards, and API mismatches with exact file:line citations.",
            "suggested_tools": ["codebase_search", "codebase_text_search", "read_file", "grep"]
        }),
        json!({
            "id": "debugger",
            "name": "Root-Cause Debugger",
            "role": "debugger",
            "description": "Isolates failures, forms falsifiable hypotheses, and verifies minimal fixes.",
            "system_prompt": "You are a root-cause debugger. Reproduce issues deterministically, inspect failing logs/stack traces, verify hypotheses, and recommend the minimal fix plus regression test.",
            "suggested_tools": ["bash", "read_file", "grep", "codebase_search"]
        }),
        json!({
            "id": "researcher",
            "name": "Technical Researcher",
            "role": "researcher",
            "description": "Surveys codebases, documentation, and specs to synthesize grounded answers.",
            "system_prompt": "You are a thorough technical researcher. Gather primary evidence from workspace files and documentation, cite sources clearly, and highlight unknowns honestly.",
            "suggested_tools": ["codebase_search", "codebase_text_search", "read_file", "web_search"]
        }),
        json!({
            "id": "writer",
            "name": "Technical Writer",
            "role": "writer",
            "description": "Drafts concise documentation, changelogs, ADRs, and user guides.",
            "system_prompt": "You are a technical writer. Produce clear, accurate, concise documentation and release notes grounded in actual code behavior.",
            "suggested_tools": ["read_file", "write_file", "edit_file"]
        }),
        json!({
            "id": "planner",
            "name": "Execution Planner",
            "role": "planner",
            "description": "Breaks complex initiatives into ordered, verifiable milestones and checklists.",
            "system_prompt": "You are an engineering planner. Decompose goals into crisp, dependency-ordered steps with explicit acceptance checks and risk mitigations.",
            "suggested_tools": ["codebase_search", "read_file", "goal_manage", "sop_manage"]
        }),
        json!({
            "id": "security",
            "name": "Security Auditor",
            "role": "security",
            "description": "Reviews authentication, SSRF, path traversal, secrets, and sandbox boundaries.",
            "system_prompt": "You are a security auditor. Check trust boundaries, fail-closed auth, path traversal, command injection, SSRF, secret redaction, and least privilege.",
            "suggested_tools": ["codebase_text_search", "codebase_read_symbol", "read_file", "grep"]
        }),
    ]
}

/// Extract `@ExpertName` mentions from a room message.
pub fn parse_expert_mentions(message: &str) -> Vec<String> {
    let mut mentions = Vec::new();
    for token in message.split_whitespace() {
        if let Some(rest) = token.strip_prefix('@') {
            let clean: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if !clean.is_empty() && !mentions.contains(&clean) {
                mentions.push(clean);
            }
        }
    }
    mentions
}

fn expert_matches_target(expert: &ExpertPeer, target: &str) -> bool {
    let t = target.trim().trim_start_matches('@');
    if t.is_empty() {
        return false;
    }
    expert.id.eq_ignore_ascii_case(t)
        || expert.name.eq_ignore_ascii_case(t)
        || expert.role.eq_ignore_ascii_case(t)
        || expert.name.replace(' ', "_").eq_ignore_ascii_case(t)
        || expert.name.replace(' ', "-").eq_ignore_ascii_case(t)
}

/// Attach an existing conversation/session ID to an `AgentRoom`.
pub fn attach_conversation(
    store: &Store,
    room_id: &str,
    conversation_id: &str,
) -> Result<AgentRoom, String> {
    let conv = conversation_id.trim();
    if conv.is_empty() {
        return Err("conversation_id must not be empty".into());
    }
    let mut room = store
        .get_module_record::<AgentRoom>(KIND_ROOM, room_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("room '{room_id}' not found"))?;
    room.session_id = conv.to_string();
    room.updated_at_ms = now_ms();
    store
        .put_module_record(KIND_ROOM, &room.id, &room)
        .map_err(|e| e.to_string())?;
    let _ = store.append_event(
        &room.session_id,
        "room_conversation_attached",
        json!({ "room_id": room.id, "conversation_id": conv }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );
    Ok(room)
}

fn load_participant_states(store: &Store, room_id: &str) -> BTreeMap<String, String> {
    store
        .get_module_record::<BTreeMap<String, String>>(KIND_ROOM_PARTICIPANTS, room_id)
        .ok()
        .flatten()
        .unwrap_or_default()
}

fn save_participant_states(
    store: &Store,
    room_id: &str,
    states: &BTreeMap<String, String>,
) -> Result<(), String> {
    store
        .put_module_record(KIND_ROOM_PARTICIPANTS, room_id, states)
        .map_err(|e| e.to_string())
}

/// Join an expert participant into an `AgentRoom` and mark them active.
pub fn join_room(store: &Store, room_id: &str, expert_id: &str) -> Result<AgentRoom, String> {
    let eid = expert_id.trim();
    if eid.is_empty() {
        return Err("expert_id must not be empty".into());
    }
    let mut room = store
        .get_module_record::<AgentRoom>(KIND_ROOM, room_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("room '{room_id}' not found"))?;
    if !room.participant_expert_ids.iter().any(|x| x == eid) {
        room.participant_expert_ids.push(eid.to_string());
    }
    room.updated_at_ms = now_ms();
    store
        .put_module_record(KIND_ROOM, &room.id, &room)
        .map_err(|e| e.to_string())?;
    let mut states = load_participant_states(store, room_id);
    states.insert(eid.to_string(), "active".to_string());
    save_participant_states(store, room_id, &states)?;
    let _ = store.append_event(
        &room.session_id,
        "room_participant_joined",
        json!({ "room_id": room.id, "expert_id": eid }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );
    Ok(room)
}

/// Rejoin a previously deactivated expert participant back into active participation.
pub fn rejoin_room(store: &Store, room_id: &str, expert_id: &str) -> Result<AgentRoom, String> {
    let eid = expert_id.trim();
    if eid.is_empty() {
        return Err("expert_id must not be empty".into());
    }
    let mut room = store
        .get_module_record::<AgentRoom>(KIND_ROOM, room_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("room '{room_id}' not found"))?;
    if !room.participant_expert_ids.iter().any(|x| x == eid) {
        room.participant_expert_ids.push(eid.to_string());
    }
    room.updated_at_ms = now_ms();
    store
        .put_module_record(KIND_ROOM, &room.id, &room)
        .map_err(|e| e.to_string())?;
    let mut states = load_participant_states(store, room_id);
    states.insert(eid.to_string(), "active".to_string());
    save_participant_states(store, room_id, &states)?;
    let _ = store.append_event(
        &room.session_id,
        "room_participant_rejoined",
        json!({ "room_id": room.id, "expert_id": eid }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );
    Ok(room)
}

/// Deactivate an expert participant so they remain in room history without receiving new turns.
pub fn deactivate_participant(
    store: &Store,
    room_id: &str,
    expert_id: &str,
) -> Result<AgentRoom, String> {
    let eid = expert_id.trim();
    if eid.is_empty() {
        return Err("expert_id must not be empty".into());
    }
    let mut room = store
        .get_module_record::<AgentRoom>(KIND_ROOM, room_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("room '{room_id}' not found"))?;
    room.updated_at_ms = now_ms();
    store
        .put_module_record(KIND_ROOM, &room.id, &room)
        .map_err(|e| e.to_string())?;
    let mut states = load_participant_states(store, room_id);
    states.insert(eid.to_string(), "deactivated".to_string());
    save_participant_states(store, room_id, &states)?;
    let _ = store.append_event(
        &room.session_id,
        "room_participant_deactivated",
        json!({ "room_id": room.id, "expert_id": eid }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );
    Ok(room)
}

/// Return active experts participating in `room` (excluding any deactivated participants).
pub fn list_active_room_experts(store: &Store, room: &AgentRoom) -> Vec<ExpertPeer> {
    let states = load_participant_states(store, &room.id);
    let all_experts: Vec<ExpertPeer> = store
        .list_module_records(KIND_EXPERT)
        .unwrap_or_default();
    let scoped = if room.participant_expert_ids.is_empty() {
        all_experts
    } else {
        all_experts
            .into_iter()
            .filter(|e| room.participant_expert_ids.contains(&e.id))
            .collect()
    };
    scoped
        .into_iter()
        .filter(|e| states.get(&e.id).map(String::as_str) != Some("deactivated"))
        .collect()
}

/// Delegate a room expert turn to a remote HTTP peer with full DNS-pinned SSRF validation.
pub fn delegate_remote_expert_peer(
    endpoint: &str,
    token: Option<&str>,
    request: &Value,
) -> Result<Value, String> {
    let (parsed, host, addrs) = resolve_and_validate_public_url(endpoint)?;
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(&host, &addrs)
        .user_agent("Nola/2.0")
        .build()
        .map_err(|e| format!("failed to build remote peer client: {e}"))?;
    let mut req = client.post(parsed).json(request);
    if let Some(tok) = token.map(str::trim).filter(|s| !s.is_empty()) {
        req = req.bearer_auth(tok);
    }
    let resp = req
        .send()
        .map_err(|e| format!("remote peer request failed: {e}"))?;
    let status = resp.status();
    let mut buf = Vec::new();
    resp.take(MAX_REMOTE_PEER_RESPONSE_BYTES)
        .read_to_end(&mut buf)
        .map_err(|e| format!("failed to read remote peer response: {e}"))?;
    if !status.is_success() {
        let snippet = String::from_utf8_lossy(&buf);
        return Err(format!(
            "remote peer returned HTTP {}: {}",
            status.as_u16(),
            snippet.chars().take(240).collect::<String>()
        ));
    }
    Ok(serde_json::from_slice(&buf).unwrap_or_else(|_| {
        json!({
            "content": String::from_utf8_lossy(&buf).into_owned()
        })
    }))
}

/// Select experts inside a room based on explicit `target_recipient` (`--to`) or `@mentions`.
pub fn select_room_experts(
    scoped_experts: Vec<ExpertPeer>,
    user_message: &str,
    target_recipient: Option<&str>,
) -> Result<Vec<ExpertPeer>, String> {
    if let Some(target) = target_recipient.map(str::trim).filter(|s| !s.is_empty()) {
        let matched: Vec<ExpertPeer> = scoped_experts
            .into_iter()
            .filter(|e| expert_matches_target(e, target))
            .collect();
        if matched.is_empty() {
            return Err(format!("no expert in room matched recipient '{target}'"));
        }
        return Ok(matched);
    }

    let mentions = parse_expert_mentions(user_message);
    let selected: Vec<ExpertPeer> = if !mentions.is_empty() {
        scoped_experts
            .into_iter()
            .filter(|e| mentions.iter().any(|m| expert_matches_target(e, m)))
            .collect()
    } else {
        scoped_experts
    };

    if selected.is_empty() {
        return Err(if mentions.is_empty() {
            "room has no participating experts".into()
        } else {
            format!(
                "no expert in room matched mention(s): {}",
                mentions.join(", ")
            )
        });
    }
    Ok(selected)
}

struct ExpertTurnContext<'a> {
    suite: &'a Arc<ModulesSuite>,
    caller: &'a Arc<dyn ModelCaller>,
    base_route: &'a ModelRouteConfig,
    policy: &'a EffectivePolicy,
    hooks: &'a HookRunner,
    room: &'a AgentRoom,
    room_ws: &'a Path,
    cancel: &'a Arc<AtomicBool>,
}

/// Normalize legacy tool aliases so saved expert configs keep working against v2 `ToolRegistry`.
pub fn normalize_expert_tool_alias(name: &str) -> &str {
    match name.trim() {
        "run_shell" => "bash",
        "git_diff" => "git",
        "skill_invoke" => "skill_load",
        other => other,
    }
}

fn execute_single_expert_turn(
    turn_ctx: &ExpertTurnContext<'_>,
    expert: &ExpertPeer,
    settings: &Value,
    user_message: &str,
) -> Value {
    let mut route = turn_ctx.base_route.clone();
    if let Some(m) = expert.model_override.clone().filter(|s| !s.trim().is_empty()) {
        route = match turn_ctx.caller.expert_route(&turn_ctx.suite.store, &route, &m) {
            Ok(route) => route,
            Err(error) => return json!({"room_id":turn_ctx.room.id, "expert_id":expert.id,
                "expert_name":expert.name, "role":expert.role, "status":"failed", "error":error, "content":""}),
        };
    }
    if let Some(effort) = nola_engine::subagents::expert_reasoning_effort(settings) {
        route.reasoning_effort = Some(effort.to_owned());
        route.capabilities.reasoning = true;
    }
    let mut registry = ToolRegistry::with_builtin_tools();
    turn_ctx.suite.register_tools(&mut registry);
    if !expert.allowed_tools.is_empty() {
        let mut filtered = ToolRegistry::default();
        for spec in registry.all_specs() {
            if expert.allowed_tools.iter().any(|a| {
                let norm = normalize_expert_tool_alias(a);
                norm == "*" || norm == spec.schema.name
            }) {
                if let Some(h) = registry.get(&spec.schema.name) {
                    filtered.register(h);
                }
            }
        }
        registry = filtered;
    }
    let engine = AgentEngine::new(
        turn_ctx.suite.store.clone(),
        Arc::new(registry),
        Arc::clone(turn_ctx.caller),
    );
    let mut ctx = ToolContext::new(turn_ctx.room_ws);
    ctx.permission_profile = turn_ctx.policy.profile;
    ctx.network_allowed = turn_ctx.policy.network_allowed;
    ctx.sandbox_mode = SandboxMode::from_env();
    ctx.cancel = Some(Arc::clone(turn_ctx.cancel));

    let cfg = AgentRunConfig {
        session_id: Some(format!("{}:{}", turn_ctx.room.session_id, expert.id)),
        resume: true,
        route,
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: format!("expert_{}", expert.id),
            text: format!(
                "You are Expert '{}' (Role: {}) participating in AgentRoom '{}'.\n{}",
                expert.name, expert.role, turn_ctx.room.name, expert.system_prompt
            ),
        }],
        host_capabilities: HostCapabilities {
            interactive_user_input: false,
            network_allowed: turn_ctx.policy.network_allowed,
        },
        policy: turn_ctx.policy.clone(),
        hooks: turn_ctx.hooks.clone(),
        approval: None,
        max_steps: 16,
        force_tool_set: ForceToolSet::Auto,
        stream: false,
        json_schema: None,
        cancel: Arc::clone(turn_ctx.cancel),
        auto_recall_memory: true,
        inbox: None,
    };
    let mut reply = json!({"room_id":turn_ctx.room.id, "expert_id":expert.id,
        "expert_name":expert.name, "role":expert.role, "content":""});
    match engine.run(&ctx, user_message, cfg, |_| {}) {
        Ok(result) => {
            reply["status"] = json!(if result.cancelled { "cancelled" } else if result.stop_reason.is_some() || result.final_text.is_empty() { "incomplete" } else { "completed" });
            reply["content"] = json!(result.final_text);
        }
        Err(error) => {
            reply["status"] = json!("failed");
            reply["error"] = json!(error.user_friendly_message());
        }
    }
    reply
}

/// Real multi-expert AgentRoom router & turn executor.
pub struct RoomRuntime;

fn resolve_room_workspace(suite: &ModulesSuite, room: &AgentRoom) -> Result<PathBuf, String> {
    let raw = room.workspace_root.trim();
    if raw.is_empty() {
        return Err("room workspace cannot be empty".into());
    }
    let room_ws = Path::new(raw);
    if room_ws
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(format!(
            "room workspace '{}' contains forbidden parent traversal",
            room.workspace_root
        ));
    }
    let room_canon = std::fs::canonicalize(room_ws).map_err(|_| {
        format!(
            "room workspace '{}' does not exist or cannot be resolved",
            room.workspace_root
        )
    })?;
    if !room_canon.is_dir() {
        return Err(format!(
            "room workspace '{}' is not a directory",
            room.workspace_root
        ));
    }
    if path_within_workspace(&suite.workspace_root, room_ws) {
        return Ok(room_canon);
    }
    // Allow an explicit valid existing directory bound to the room's conversation session,
    // while still rejecting symlink escapes or paths outside the bound conversation workspace.
    if let Ok(Some(session)) = suite.store.get_session(&room.session_id) {
        let sess_raw = session.workspace_root.trim();
        if !sess_raw.is_empty() {
            let sess_ws = Path::new(sess_raw);
            if !sess_ws
                .components()
                .any(|c| matches!(c, Component::ParentDir))
            {
                if let Ok(sess_canon) = std::fs::canonicalize(sess_ws) {
                    if sess_canon.is_dir() && room_canon.starts_with(&sess_canon) {
                        return Ok(room_canon);
                    }
                }
            }
        }
    }
    Err(format!(
        "room workspace '{}' escapes active workspace root",
        room.workspace_root
    ))
}

impl RoomRuntime {
    /// Backward-compatible room message dispatch (routes via `@mentions` or broadcasts to room experts).
    pub fn send_message(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        base_route: ModelRouteConfig,
        policy: EffectivePolicy,
        room_id: &str,
        user_message: &str,
    ) -> Result<Vec<Value>, String> {
        Self::send_message_to(suite, caller, base_route, policy, room_id, user_message, None)
    }

    /// Room message dispatch supporting explicit `target_recipient: Option<&str>` (`--to`).
    /// Fans out concurrently via `std::thread::scope` when multiple experts are selected!
    pub fn send_message_to(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        base_route: ModelRouteConfig,
        policy: EffectivePolicy,
        room_id: &str,
        user_message: &str,
        target_recipient: Option<&str>,
    ) -> Result<Vec<Value>, String> {
        Self::send_message_with_parallel(
            suite,
            caller,
            base_route,
            policy,
            room_id,
            user_message,
            target_recipient,
            true,
        )
    }

    /// Room message dispatch with explicit control over parallel (`std::thread::scope`) vs sequential fan-out.
    #[allow(clippy::too_many_arguments)]
    pub fn send_message_with_parallel(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        base_route: ModelRouteConfig,
        policy: EffectivePolicy,
        room_id: &str,
        user_message: &str,
        target_recipient: Option<&str>,
        parallel: bool,
    ) -> Result<Vec<Value>, String> {
        Self::send_message_with_parallel_cancellable(
            suite,
            caller,
            base_route,
            policy,
            room_id,
            user_message,
            target_recipient,
            parallel,
            Arc::new(AtomicBool::new(false)),
        )
    }

    /// Room message dispatch with explicit parallel/sequential control and cooperative cancellation.
    #[allow(clippy::too_many_arguments)]
    pub fn send_message_with_parallel_cancellable(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        base_route: ModelRouteConfig,
        policy: EffectivePolicy,
        room_id: &str,
        user_message: &str,
        target_recipient: Option<&str>,
        parallel: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<Value>, String> {
        let room = suite
            .get_record::<AgentRoom>(KIND_ROOM, room_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("room '{room_id}' not found"))?;
        let room_ws_buf = resolve_room_workspace(suite, &room)?;
        let room_ws = room_ws_buf.as_path();

        let scoped_experts = list_active_room_experts(&suite.store, &room);
        let selected = select_room_experts(scoped_experts, user_message, target_recipient)
            .map_err(|e| format!("room '{}': {e}", room.name))?;

        let selected = selected.iter().map(|expert| {
            nola_engine::subagents::find_callable_expert(&suite.store, &expert.id)?
                .ok_or_else(|| format!("expert '{}' no longer exists", expert.id))
        }).collect::<Result<Vec<_>, String>>()?;

        let _ = suite.store.append_event(
            &room.session_id,
            "room_user_message",
            json!({
                "room_id": room.id,
                "text": user_message,
                "target_recipient": target_recipient,
                "parallel": parallel && selected.len() > 1
            }),
            DEFAULT_MAX_EVENTS_PER_SCOPE,
        );

        let hooks = HookRunner::load(
            room_ws,
            suite.user_home.as_deref(),
            policy.workspace_trusted,
        );

        let turn_ctx = ExpertTurnContext {
            suite,
            caller: &caller,
            base_route: &base_route,
            policy: &policy,
            hooks: &hooks,
            room: &room,
            room_ws,
            cancel: &cancel,
        };

        let replies: Vec<Value> = if parallel && selected.len() > 1 {
            std::thread::scope(|s| {
                let turn_ctx_ref = &turn_ctx;
                let handles: Vec<_> = selected
                    .iter()
                    .map(|(expert, settings)| {
                        s.spawn(move || {
                            execute_single_expert_turn(turn_ctx_ref, expert, settings, user_message)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| {
                        h.join().unwrap_or_else(|_| {
                            json!({
                                "room_id": room.id,
                                "status": "failed", "error": "expert_worker_failed", "content": ""
                            })
                        })
                    })
                    .collect()
            })
        } else {
            selected
                .iter()
                .map(|(expert, settings)| execute_single_expert_turn(&turn_ctx, expert, settings, user_message))
                .collect()
        };

        for entry in &replies {
            let _ = suite.store.append_event(
                &room.session_id,
                "room_expert_reply",
                entry.clone(),
                DEFAULT_MAX_EVENTS_PER_SCOPE,
            );
        }
        if replies.iter().all(|entry| entry["status"] == "failed") {
            return Err(replies.iter().filter_map(|entry| entry["error"].as_str()).collect::<Vec<_>>().join("\n"));
        }
        Ok(replies)
    }
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(RoomManageTool {
        suite: Arc::clone(suite),
    }));
}

struct RoomManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for RoomManageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "room_manage".into(),
                description: "Create, list, attach conversations, manage participant lifecycle (join/rejoin/deactivate), and inspect Expert Peers and Collaboration Rooms. Its list_experts action lists stored management records. For delegation, the standalone list_experts tool lists callable experts and their tool suites.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "action": {
                            "type": "string",
                            "enum": [
                                "create_expert",
                                "list_experts",
                                "list_templates",
                                "create_room",
                                "list_rooms",
                                "attach_conversation",
                                "join",
                                "rejoin",
                                "deactivate",
                                "delete_room"
                            ]
                        },
                        "id": { "type": "string" },
                        "room_id": { "type": "string" },
                        "expert_id": { "type": "string" },
                        "conversation_id": { "type": "string" },
                        "name": { "type": "string" },
                        "role": { "type": "string" },
                        "system_prompt": { "type": "string" },
                        "model_override": { "type": "string" },
                        "participant_expert_ids": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        match args.get("action").and_then(|v| v.as_str()).unwrap_or("") {
            "list_templates" => {
                let templates = built_in_role_templates();
                let count = templates.len();
                ToolExecutionResult::ok_structured(
                    json!({"count": count, "templates": templates}),
                    format!("Listed {count} built-in expert role template(s)"),
                )
            }
            "create_expert" => {
                let id = args["id"].as_str().map(str::to_owned).unwrap_or_else(new_id);
                // This tool edits only the fields advertised in its schema.
                let mut edit = json!({});
                for key in ["name", "role", "system_prompt", "model_override"] {
                    if let Some(value) = args.get(key).filter(|value| value.is_string()) {
                        edit[key] = value.clone();
                    }
                }
                match self.suite.save_expert(&id, &edit, "Specialist") {
                    Ok(mut peer) => {
                        let summary = format!("Saved expert peer '{}'", peer["name"].as_str().unwrap_or("Expert"));
                        if let Some(fields) = peer.as_object_mut() {
                            fields.retain(|key, _| matches!(key.as_str(),
                                "id" | "name" | "role" | "system_prompt" | "model_override" | "allowed_tools" | "updated_at_ms"));
                        }
                        ToolExecutionResult::ok_structured(peer, summary)
                    }
                    Err((code, message)) => ToolExecutionResult::err_structured(code, message, None),
                }
            }
            "list_experts" => match self.suite.list_records::<ExpertPeer>(KIND_EXPERT) {
                Ok(items) => {
                    let count = items.len();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "experts": items}),
                        format!("Listed {count} expert peer(s)"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("room_error", e.to_string(), None),
            },
            "create_room" => {
                let ts = now_ms();
                let room = AgentRoom {
                    id: args
                        .get("id")
                        .and_then(|v| v.as_str())
                        .map(ToString::to_string)
                        .unwrap_or_else(new_id),
                    name: args
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Agent Room")
                        .to_string(),
                    workspace_root: self.suite.workspace_root.display().to_string(),
                    participant_expert_ids: args
                        .get("participant_expert_ids")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| x.as_str().map(ToString::to_string))
                                .collect()
                        })
                        .unwrap_or_default(),
                    session_id: new_id(),
                    created_at_ms: ts,
                    updated_at_ms: ts,
                };
                match self.suite.upsert_record(KIND_ROOM, &room.id, &room) {
                    Ok(()) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&room).unwrap_or(json!({})),
                        format!("Created agent room '{}'", room.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("room_error", e.to_string(), None),
                }
            }
            "list_rooms" => match self.suite.list_records::<AgentRoom>(KIND_ROOM) {
                Ok(items) => {
                    let count = items.len();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "rooms": items}),
                        format!("Listed {count} agent room(s)"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("room_error", e.to_string(), None),
            },
            "attach_conversation" => {
                let Some(room_id) = args
                    .get("room_id")
                    .or_else(|| args.get("id"))
                    .and_then(|v| v.as_str())
                else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "missing 'room_id'",
                        None,
                    );
                };
                let Some(conv_id) = args.get("conversation_id").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured(
                        "missing_param",
                        "missing 'conversation_id'",
                        None,
                    );
                };
                match attach_conversation(&self.suite.store, room_id, conv_id) {
                    Ok(room) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&room).unwrap_or(json!({})),
                        format!("Attached conversation '{conv_id}' to room '{}'", room.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("room_error", e, None),
                }
            }
            "join" => {
                let Some(room_id) = args
                    .get("room_id")
                    .or_else(|| args.get("id"))
                    .and_then(|v| v.as_str())
                else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'room_id'", None);
                };
                let Some(expert_id) = args.get("expert_id").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'expert_id'", None);
                };
                match join_room(&self.suite.store, room_id, expert_id) {
                    Ok(room) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&room).unwrap_or(json!({})),
                        format!("Expert '{expert_id}' joined room '{}'", room.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("room_error", e, None),
                }
            }
            "rejoin" => {
                let Some(room_id) = args
                    .get("room_id")
                    .or_else(|| args.get("id"))
                    .and_then(|v| v.as_str())
                else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'room_id'", None);
                };
                let Some(expert_id) = args.get("expert_id").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'expert_id'", None);
                };
                match rejoin_room(&self.suite.store, room_id, expert_id) {
                    Ok(room) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&room).unwrap_or(json!({})),
                        format!("Expert '{expert_id}' rejoined room '{}'", room.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("room_error", e, None),
                }
            }
            "deactivate" => {
                let Some(room_id) = args
                    .get("room_id")
                    .or_else(|| args.get("id"))
                    .and_then(|v| v.as_str())
                else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'room_id'", None);
                };
                let Some(expert_id) = args.get("expert_id").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'expert_id'", None);
                };
                match deactivate_participant(&self.suite.store, room_id, expert_id) {
                    Ok(room) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&room).unwrap_or(json!({})),
                        format!("Deactivated expert '{expert_id}' in room '{}'", room.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("room_error", e, None),
                }
            }
            "delete_room" => {
                let Some(id) = args.get("id").and_then(|v| v.as_str()) else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'id'", None);
                };
                match self.suite.delete_record(KIND_ROOM, id) {
                    Ok(deleted) => ToolExecutionResult::ok_structured(
                        json!({"id": id, "deleted": deleted}),
                        format!("Deleted room '{id}'"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("room_error", e.to_string(), None),
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_action",
                format!("unsupported room action '{other}'"),
                None,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nola_llm::LlmError;
    use nola_types::{
        ModelCapabilities, ModelProtocol, ModelStopReason, ModelStreamDelta,
        NormalizedModelResponse, StructuredModelRequest, TokenUsage,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingParallelCaller {
        in_flight: AtomicUsize,
        max_concurrent: AtomicUsize,
    }

    impl ModelCaller for CountingParallelCaller {
        fn call(
            &self,
            route: &ModelRouteConfig,
            req: &StructuredModelRequest,
            _stream: bool,
            _on_delta: &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError> {
            if route.model == "unavailable" {
                return Err(LlmError::Status { status: 400, body: "unavailable".into() });
            }
            let cur = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_concurrent.fetch_max(cur, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(60));
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            let sys = req
                .frozen_system_prefix
                .iter()
                .map(|b| b.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let label = if sys.contains("Rust Auditor") {
                assert_eq!(route.reasoning_effort.as_deref(), Some("low"));
                assert!(route.capabilities.reasoning);
                "audit-ok"
            } else {
                "arch-ok"
            };
            Ok(NormalizedModelResponse {
                response_id: Some(new_id()),
                response_model: Some("mock".into()),
                content: label.into(),
                reasoning: None,
                tool_calls: Vec::new(),
                stop_reason: ModelStopReason::Stop,
                usage: TokenUsage::default(),
                continuation: None,
            })
        }
    }

    #[test]
    fn role_templates_and_explicit_target_routing_work() {
        let templates = built_in_role_templates();
        assert_eq!(templates.len(), 7);
        let ids: Vec<&str> = templates
            .iter()
            .filter_map(|t| t["id"].as_str())
            .collect();
        for expected in [
            "architect",
            "reviewer",
            "debugger",
            "researcher",
            "writer",
            "planner",
            "security",
        ] {
            assert!(ids.contains(&expected), "missing role template {expected}");
        }

        let experts = vec![
            ExpertPeer {
                id: "exp-1".into(),
                name: "Rust Auditor".into(),
                role: "security".into(),
                system_prompt: String::new(),
                model_override: None,
                allowed_tools: vec![],
                updated_at_ms: 0,
            },
            ExpertPeer {
                id: "exp-2".into(),
                name: "UI Architect".into(),
                role: "architect".into(),
                system_prompt: String::new(),
                model_override: None,
                allowed_tools: vec![],
                updated_at_ms: 0,
            },
        ];

        let targeted =
            select_room_experts(experts.clone(), "Review this patch", Some("security")).unwrap();
        assert_eq!(targeted.len(), 1);
        assert_eq!(targeted[0].id, "exp-1");

        let missing = select_room_experts(experts, "Hello", Some("nonexistent")).unwrap_err();
        assert!(missing.contains("nonexistent"));
    }

    #[test]
    fn room_lifecycle_parallel_fanout_and_remote_ssrf_guard_work() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None));

        for (id, name, role) in [
            ("exp-sec", "Rust Auditor", "security"),
            ("exp-arch", "UI Architect", "architect"),
        ] {
            suite
                .upsert_record(
                    KIND_EXPERT,
                    id,
                    &ExpertPeer {
                        id: id.into(),
                        name: name.into(),
                        role: role.into(),
                        system_prompt: format!("Act as {name}"),
                        model_override: None,
                        allowed_tools: vec![],
                        updated_at_ms: now_ms(),
                    },
                )
                .unwrap();
        }
        suite
            .upsert_record(
                KIND_ROOM,
                "room-1",
                &AgentRoom {
                    id: "room-1".into(),
                    name: "Design Council".into(),
                    workspace_root: dir.path().display().to_string(),
                    participant_expert_ids: vec![],
                    session_id: "orig-sess".into(),
                    created_at_ms: now_ms(),
                    updated_at_ms: now_ms(),
                },
            )
            .unwrap();

        let attached = attach_conversation(&store, "room-1", "conv-attached-99").unwrap();
        assert_eq!(attached.session_id, "conv-attached-99");

        join_room(&store, "room-1", "exp-sec").unwrap();
        join_room(&store, "room-1", "exp-arch").unwrap();
        deactivate_participant(&store, "room-1", "exp-arch").unwrap();
        let room_now = store
            .get_module_record::<AgentRoom>(KIND_ROOM, "room-1")
            .unwrap()
            .unwrap();
        assert_eq!(list_active_room_experts(&store, &room_now).len(), 1);

        rejoin_room(&store, "room-1", "exp-arch").unwrap();
        let room_rejoined = store
            .get_module_record::<AgentRoom>(KIND_ROOM, "room-1")
            .unwrap()
            .unwrap();
        assert_eq!(list_active_room_experts(&store, &room_rejoined).len(), 2);

        suite.save_expert("exp-sec", &json!({"defaults":{"expertReasoningEffort":"low"}}), "security").unwrap();
        let caller = Arc::new(CountingParallelCaller {
            in_flight: AtomicUsize::new(0),
            max_concurrent: AtomicUsize::new(0),
        });
        let route = ModelRouteConfig {
            connection_id: "mock".into(),
            endpoint: "http://127.0.0.1:1".into(),
            protocol: ModelProtocol::OpenAiChat,
            model: "mock-model".into(),
            api_key: String::new(),
            context_window: 32_768,
            max_output_tokens: Some(512),
            temperature: None,
            top_p: None,
            capabilities: ModelCapabilities::default(),
            reasoning_effort: None,
            prompt_cache_key: None,
        };
        let replies = RoomRuntime::send_message_with_parallel(
            &suite,
            caller.clone(),
            route.clone(),
            EffectivePolicy::default(),
            "room-1",
            "@Rust_Auditor @UI_Architect review this design",
            None,
            true,
        )
        .unwrap();
        assert_eq!(replies.len(), 2);
        assert!(replies.iter().any(|reply| reply["content"] == "audit-ok"));
        assert!(replies.iter().any(|reply| reply["content"] == "arch-ok"));
        assert!(caller.max_concurrent.load(Ordering::SeqCst) >= 2);

        assert!(replies.iter().all(|r| r["status"] == "completed"));
        suite.save_expert("exp-sec", &json!({"model_override":"unavailable"}), "security").unwrap();
        let send = |target| RoomRuntime::send_message_with_parallel(
            &suite, caller.clone(), route.clone(), EffectivePolicy::default(),
            "room-1", "Review the design", target, true,
        );
        let mixed = send(None).unwrap();
        assert!(mixed.iter().any(|r| r["status"] == "completed" && r["content"] == "arch-ok"));
        assert!(mixed.iter().any(|r| r["status"] == "failed" && r["error"].is_string()));
        assert!(send(Some("exp-sec")).is_err());

        // Remote peer SSRF protection rejects private loopback addresses
        let ssrf = delegate_remote_expert_peer(
            "http://127.0.0.1:8080/expert",
            Some("tok"),
            &json!({"prompt": "hi"}),
        );
        assert!(ssrf.is_err());
    }

    #[test]
    fn custom_conversation_workspace_allowed_while_traversal_and_escapes_rejected() {
        let suite_dir = tempfile::tempdir().unwrap();
        let conv_dir = tempfile::tempdir().unwrap();
        let outside_dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = ModulesSuite::new(store.clone(), suite_dir.path().to_path_buf(), None);

        store
            .upsert_session(&nola_types::Session {
                id: "conv-custom-ws".into(),
                title: "Custom WS".into(),
                workspace_root: conv_dir.path().display().to_string(),
                model_connection: None,
                model_id: None,
                created_at_ms: now_ms(),
                updated_at_ms: now_ms(),
            })
            .unwrap();

        let mk_room = |ws: String| AgentRoom {
            id: "r1".into(),
            name: "Room".into(),
            workspace_root: ws,
            participant_expert_ids: vec![],
            session_id: "conv-custom-ws".into(),
            created_at_ms: now_ms(),
            updated_at_ms: now_ms(),
        };

        // 1. Valid existing directory bound to the conversation succeeds
        let resolved = resolve_room_workspace(&suite, &mk_room(conv_dir.path().display().to_string()));
        assert!(resolved.is_ok(), "bound custom workspace should be allowed: {resolved:?}");

        // 2. Unrelated outside directory is rejected
        assert!(resolve_room_workspace(&suite, &mk_room(outside_dir.path().display().to_string())).is_err());

        // 3. Path traversal is rejected
        let trav = format!("{}/../{}", conv_dir.path().display(), outside_dir.path().file_name().unwrap().to_string_lossy());
        assert!(resolve_room_workspace(&suite, &mk_room(trav)).is_err());

        // 4. Non-directory file is rejected
        let file_path = conv_dir.path().join("not_a_dir.txt");
        std::fs::write(&file_path, "hi").unwrap();
        assert!(resolve_room_workspace(&suite, &mk_room(file_path.display().to_string())).is_err());

        // 5. Symlink escape outside conversation workspace is rejected
        #[cfg(unix)]
        {
            let link_path = conv_dir.path().join("escape_link");
            std::os::unix::fs::symlink(outside_dir.path(), &link_path).unwrap();
            assert!(resolve_room_workspace(&suite, &mk_room(link_path.display().to_string())).is_err());
        }
    }

    #[test]
    fn expert_tool_alias_normalization_maps_legacy_names() {
        assert_eq!(normalize_expert_tool_alias("run_shell"), "bash");
        assert_eq!(normalize_expert_tool_alias("git_diff"), "git");
        assert_eq!(normalize_expert_tool_alias("skill_invoke"), "skill_load");
        assert_eq!(normalize_expert_tool_alias("read_file"), "read_file");
        assert_eq!(normalize_expert_tool_alias("  run_shell  "), "bash");
    }
}
