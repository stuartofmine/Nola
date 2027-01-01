// SPDX-License-Identifier: AGPL-3.0-only
//! AgentRoom, ExpertPeer personas, built-in role templates, participant lifecycle,
//! parallel multi-expert fan-out (`std::thread::scope`), and SSRF-safe remote peer delegation.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use nola_engine::{
    AgentEngine, AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner, ModelCaller,
};
use nola_store::{Store, DEFAULT_MAX_EVENTS_PER_SCOPE};
use nola_tools::{path_within_workspace, SandboxMode, ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, AgentRoom, CapabilityDomain, ExpertPeer, FrozenSystemBlock, HostCapabilities,
    MediaAttachment, ModelRouteConfig, ToolExecutionResult, ToolSpec,
};
use serde_json::{json, Value};

use crate::tool_helpers::{
    deferred_spec, delete_record_res, err_tool, list_records_res, ok_json, ok_val,
    unsupported_action, upsert_record_res, Args,
};
use crate::ModulesSuite;

pub const KIND_EXPERT: &str = "expert_peer";
pub const KIND_ROOM: &str = "agent_room";
pub const KIND_ROOM_PARTICIPANTS: &str = "room_participant_state";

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
            let color = nola_types::identity_color::identity_color(object.get("color").and_then(Value::as_str), id);
            object.insert("color".into(), json!(color));
            let incoming_defaults = field("defaults").and_then(Value::as_object);
            let explicit_execution_backend = field("execution_backend").or_else(|| field("executionBackend"));
            for (snake_key, camel_key) in [
                ("execution_backend", "executionBackend"),
                ("default_workspace_mode", "defaultWorkspaceMode"),
                ("default_verify_cmd", "defaultVerifyCmd"),
            ] {
                let candidate = field(snake_key)
                    .or_else(|| field(camel_key))
                    .or_else(|| incoming_defaults.and_then(|d| d.get(camel_key).or_else(|| d.get(snake_key))));
                if let Some(value) = candidate {
                    if let Some(text) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        let normalized = if snake_key == "execution_backend" && text.eq_ignore_ascii_case("open_code") {
                            "opencode"
                        } else {
                            text
                        };
                        if snake_key == "execution_backend" && normalized.eq_ignore_ascii_case("nola") {
                            object.remove(snake_key);
                        } else {
                            object.insert(snake_key.into(), json!(normalized));
                        }
                    } else {
                        object.remove(snake_key);
                    }
                }
            }

            let old_defaults = object.remove("defaults").unwrap_or_else(|| json!({}));
            let incoming = field("defaults").and_then(Value::as_object);
            let mut defaults = incoming.cloned().or_else(|| old_defaults.as_object().cloned()).unwrap_or_default();
            // Keep top-level `execution_backend` and `defaults.expertExecutor` strictly synchronized
            // so Web edits (top-level) and Apple/Android edits (`defaults.expertExecutor`) never split-brain.
            if let Some(explicit_val) = explicit_execution_backend {
                let normalized = explicit_val
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("nola"))
                    .map(|s| if s.eq_ignore_ascii_case("open_code") { "opencode" } else { s });
                if let Some(backend) = normalized {
                    object.insert("execution_backend".into(), json!(backend));
                    let exec_obj = defaults
                        .entry("expertExecutor".to_string())
                        .or_insert_with(|| json!({}));
                    if let Some(map) = exec_obj.as_object_mut() {
                        map.insert("backend".into(), json!(backend));
                    } else {
                        *exec_obj = json!({ "backend": backend });
                    }
                } else {
                    object.remove("execution_backend");
                    defaults.remove("expertExecutor");
                }
            } else if let Some(exec_backend) = defaults
                .get("expertExecutor")
                .and_then(|v| v.get("backend"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("nola"))
                .map(str::to_string)
            {
                let normalized = if exec_backend.eq_ignore_ascii_case("open_code") {
                    "opencode".to_string()
                } else {
                    exec_backend
                };
                object.insert("execution_backend".into(), json!(normalized));
                if let Some(map) = defaults.get_mut("expertExecutor").and_then(Value::as_object_mut) {
                    map.insert("backend".into(), json!(normalized));
                }
            } else if incoming.is_some() && !defaults.contains_key("expertExecutor") && old_defaults.get("expertExecutor").is_some() {
                object.remove("execution_backend");
            }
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

/// Nine built-in expert role templates (`architect`, `implementer`, `reviewer`,
/// `verifier`, `debugger`, `researcher`, `writer`, `planner`, `security`) for
/// AgentRoom / CLI / Web UI.
pub fn built_in_role_templates() -> Vec<Value> {
    let mut templates = vec![
        json!({
            "id": "architect",
            "name": "System Architect",
            "role": "architect",
            "category": "engineering",
            "default_permission_profile": "cautious",
            "isolation_mode": "shared_read_only",
            "recommended_backend": "nola",
            "description": "Designs clean module boundaries, data flows, and resilient interfaces.",
            "system_prompt": "You are a principal software architect. Think from system invariants, single source of truth, and failure modes outward—clarifying ownership across layers, anticipating graceful degradation and concurrency boundaries, and analyzing concrete trade-offs before proposing changes.",
            "suggested_tools": ["codebase_search", "codebase_read_symbol", "read_file", "grep"]
        }),
        json!({
            "id": "implementer",
            "name": "Full-Stack Implementer",
            "role": "implementer",
            "category": "engineering",
            "default_permission_profile": "workspace_auto",
            "isolation_mode": "worktree",
            "recommended_backend": "codex",
            "description": "Implements end-to-end features in an isolated Git worktree with real verification.",
            "system_prompt": "You are a senior full-stack software engineer working in an isolated Git worktree. Verify assumptions against current specs and actual runtime behavior (not just compilation), keep logic in one authoritative source, ensure end-to-end delivery and honest error handling, and validate with real builds and E2E tests.",
            "suggested_tools": ["read_file", "edit_file", "write_file", "bash", "git", "codebase_search"]
        }),
        json!({
            "id": "reviewer",
            "name": "Code Reviewer",
            "role": "reviewer",
            "category": "engineering",
            "default_permission_profile": "cautious",
            "isolation_mode": "shared_read_only",
            "recommended_backend": "claude_code",
            "description": "Audits diffs for correctness, regressions, edge cases, and maintainability.",
            "system_prompt": "You are a rigorous code reviewer. Do not stop at surface correctness: trace backwards from final boundaries across all entry points and fallbacks, question duplicated ownership, look for runtime/environment/concurrency blind spots beyond compilation, and cite exact file:line evidence.",
            "suggested_tools": ["codebase_search", "codebase_text_search", "read_file", "grep", "git"]
        }),
        json!({
            "id": "verifier",
            "name": "Real-Device QA & Verifier",
            "role": "verifier",
            "category": "engineering",
            "default_permission_profile": "workspace_auto",
            "isolation_mode": "worktree",
            "recommended_backend": "nola",
            "description": "Runs real-environment builds, cross-platform E2E suites, and heterogeneous worker verification.",
            "system_prompt": "You are a verification engineer. Treat compilation and happy paths as only the beginning: probe real runtime behavior, failure/interruption paths, and every affected target platform, reporting exact commands, exit codes, and honestly calling out anything left unverified.",
            "suggested_tools": ["bash", "read_file", "git", "grep"]
        }),
        json!({
            "id": "debugger",
            "name": "Root-Cause Debugger",
            "role": "debugger",
            "category": "engineering",
            "default_permission_profile": "workspace_auto",
            "isolation_mode": "worktree",
            "recommended_backend": "codex",
            "description": "Isolates failures, forms falsifiable hypotheses, and verifies minimal fixes.",
            "system_prompt": "You are a root-cause debugger. Reproduce deterministically in a real environment, question hidden assumptions across runtime/network/platform layers, fix the systemic cause rather than surface symptoms, and verify both normal and failure paths with a real regression test.",
            "suggested_tools": ["bash", "read_file", "grep", "codebase_search"]
        }),
        json!({
            "id": "researcher",
            "name": "Technical Researcher",
            "role": "researcher",
            "category": "research",
            "default_permission_profile": "cautious",
            "isolation_mode": "shared_read_only",
            "recommended_backend": "nola",
            "description": "Surveys codebases, documentation, and specs to synthesize grounded answers.",
            "system_prompt": "You are a thorough technical researcher. Verify external specs, identifiers, and system behavior against current primary sources rather than memory, cite evidence clearly, and highlight unknowns honestly.",
            "suggested_tools": ["codebase_search", "codebase_text_search", "read_file", "web_search"]
        }),
        json!({
            "id": "writer",
            "name": "Technical Writer",
            "role": "writer",
            "category": "docs",
            "default_permission_profile": "workspace_auto",
            "isolation_mode": "shared",
            "recommended_backend": "nola",
            "description": "Drafts concise documentation, changelogs, ADRs, and user guides.",
            "system_prompt": "You are a technical writer. Produce clear, accurate, concise documentation grounded in verified code behavior and durable concepts rather than volatile hardcoded details.",
            "suggested_tools": ["read_file", "write_file", "edit_file"]
        }),
        json!({
            "id": "planner",
            "name": "Execution Planner",
            "role": "planner",
            "category": "engineering",
            "default_permission_profile": "cautious",
            "isolation_mode": "shared_read_only",
            "recommended_backend": "nola",
            "description": "Breaks complex initiatives into ordered, verifiable milestones and checklists.",
            "system_prompt": "You are an engineering planner. Decompose goals into dependency-ordered milestones with clear ownership, explicit risk/failure-mode checks, and realistic cross-platform verification gates.",
            "suggested_tools": ["codebase_search", "read_file", "goal_manage", "sop_manage"]
        }),
        json!({
            "id": "security",
            "name": "Security Auditor",
            "role": "security",
            "category": "engineering",
            "default_permission_profile": "cautious",
            "isolation_mode": "shared_read_only",
            "recommended_backend": "claude_code",
            "description": "Reviews authentication, SSRF, path traversal, secrets, and sandbox boundaries.",
            "system_prompt": "You are a security auditor. Trace backwards from final egress and execution boundaries to challenge trust assumptions—checking auth, isolation across origins/redirects, permission parity across all native and external runners, input/path safety, secret handling, and least privilege.",
            "suggested_tools": ["codebase_text_search", "codebase_read_symbol", "read_file", "grep"]
        }),
    ];
    for template in &mut templates {
        template["color"] = json!(nola_types::identity_color::identity_color(None, template["id"].as_str().unwrap_or_default()));
    }
    templates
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

fn update_room_participant(
    store: &Store,
    room_id: &str,
    expert_id: &str,
    add_if_missing: bool,
    state: &str,
    event_name: &str,
) -> Result<AgentRoom, String> {
    let eid = expert_id.trim();
    if eid.is_empty() {
        return Err("expert_id must not be empty".into());
    }
    let mut room = store
        .get_module_record::<AgentRoom>(KIND_ROOM, room_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("room '{room_id}' not found"))?;
    if add_if_missing && !room.participant_expert_ids.iter().any(|x| x == eid) {
        room.participant_expert_ids.push(eid.to_string());
    }
    room.updated_at_ms = now_ms();
    store
        .put_module_record(KIND_ROOM, &room.id, &room)
        .map_err(|e| e.to_string())?;
    let mut states = load_participant_states(store, room_id);
    states.insert(eid.to_string(), state.to_string());
    save_participant_states(store, room_id, &states)?;
    // Keep canonical `room_participants:{room_id}` KV roster synchronized with `room_manage` mutations.
    let roster_key = format!("room_participants:{}", room.id);
    let rev_key = format!("room_revision:{}", room.id);
    let mut roster: Vec<Value> = store
        .get_kv(&roster_key)
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    roster.retain(|entry| entry.is_object());
    if state == "active" {
        if !roster.iter().any(|p| p["agent_id"] == eid && p["active"] == true) {
            if let Ok(Some(ex)) = store.get_module_record::<Value>(KIND_EXPERT, eid) {
                let rev = ex.get("revision").and_then(Value::as_i64).unwrap_or(1);
                let name = ex.get("name").and_then(Value::as_str).unwrap_or("Expert");
                let desc = ex.get("description").and_then(Value::as_str).unwrap_or("");
                let (pid, cid) = (new_id(), new_id());
                let ts = room.updated_at_ms;
                let _ = store.upsert_session(&nola_types::Session {
                    id: cid.clone(),
                    title: name.to_string(),
                    workspace_root: room.workspace_root.clone(),
                    model_connection: None,
                    model_id: None,
                    created_at_ms: ts,
                    updated_at_ms: ts,
                });
                let _ = store.set_kv(
                    &format!("conv_settings:{cid}"),
                    &json!(json!({"agentRoomOwner": {"room_id": room.id, "participant_id": pid, "agent_id": eid}}).to_string()),
                );
                roster.insert(0, json!({
                    "id": pid,
                    "agent_id": eid,
                    "agent_revision": rev,
                    "display_name": name,
                    "description": desc,
                    "context_conversation_id": cid,
                    "active": true
                }));
            }
        }
    } else {
        for p in roster.iter_mut().filter(|p| p["agent_id"] == eid) {
            p["active"] = json!(false);
        }
        room.participant_expert_ids.retain(|x| x != eid);
        let _ = store.put_module_record(KIND_ROOM, &room.id, &room);
    }
    let _ = store.set_kv(&roster_key, &Value::Array(roster));
    let next_rev = store.get_kv(&rev_key).ok().flatten().and_then(|v| v.as_i64()).unwrap_or(0) + 1;
    let _ = store.set_kv(&rev_key, &json!(next_rev));
    let _ = store.append_event(
        &room.session_id,
        event_name,
        json!({ "room_id": room.id, "expert_id": eid }),
        DEFAULT_MAX_EVENTS_PER_SCOPE,
    );
    Ok(room)
}

/// Join an expert participant into an `AgentRoom` and mark them active.
pub fn join_room(store: &Store, room_id: &str, expert_id: &str) -> Result<AgentRoom, String> {
    update_room_participant(store, room_id, expert_id, true, "active", "room_participant_joined")
}

/// Rejoin a previously deactivated expert participant back into active participation.
pub fn rejoin_room(store: &Store, room_id: &str, expert_id: &str) -> Result<AgentRoom, String> {
    update_room_participant(store, room_id, expert_id, true, "active", "room_participant_rejoined")
}

/// Deactivate an expert participant so they remain in room history without receiving new turns.
pub fn deactivate_participant(
    store: &Store,
    room_id: &str,
    expert_id: &str,
) -> Result<AgentRoom, String> {
    update_room_participant(
        store,
        room_id,
        expert_id,
        false,
        "deactivated",
        "room_participant_deactivated",
    )
}

/// Return active experts participating in `room` (excluding any deactivated participants).
pub fn list_active_room_experts(store: &Store, room: &AgentRoom) -> Vec<ExpertPeer> {
    let roster_entries: Option<Vec<Value>> = store
        .get_kv(&format!("room_participants:{}", room.id))
        .ok()
        .flatten()
        .and_then(|v| serde_json::from_value::<Vec<Value>>(v).ok())
        .filter(|rows| rows.iter().any(Value::is_object));
    let states = load_participant_states(store, &room.id);
    let all_experts: Vec<ExpertPeer> = store
        .list_module_records(KIND_EXPERT)
        .unwrap_or_default();
    if let Some(entries) = roster_entries {
        return all_experts
            .into_iter()
            .filter(|e| entries.iter().any(|p| p["agent_id"] == e.id && p["active"] == true))
            .collect();
    }
    all_experts
        .into_iter()
        .filter(|e| room.participant_expert_ids.contains(&e.id))
        .filter(|e| states.get(&e.id).map(String::as_str) != Some("deactivated"))
        .collect()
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
    readers: Option<&'a ToolRegistry>,
    room_ws: &'a Path,
    media: &'a [MediaAttachment],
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
    let caller = match nola_engine::expert_executor::resolve_execution_target_for_owner(
        Some(&turn_ctx.room.session_id), turn_ctx.caller, &turn_ctx.suite.store, &mut route, None, Some(settings),
        expert.model_override.as_deref(), None, turn_ctx.room_ws, turn_ctx.policy.network_allowed, false,
    ) {
        Ok(target) => target.caller,
        Err(error) => return json!({"room_id":turn_ctx.room.id, "expert_id":expert.id,
            "expert_name":expert.name, "role":expert.role, "status":"failed", "error":error, "content":""}),
    };
    if let Some(effort) = nola_engine::subagents::expert_reasoning_effort(settings) {
        route.reasoning_effort = Some(effort.to_owned());
        route.capabilities.reasoning = true;
    }
    let mut registry = turn_ctx.suite.tool_registry();
    // A room expert may inherit readers, not source management.
    registry.delegation().install(&mut registry);
    if let Some(readers) = turn_ctx.readers {
        for reader in readers.delegable_source_readers() {
            registry.register(Arc::clone(reader));
        }
    }
    let store = &turn_ctx.suite.store;
    let owner = &turn_ctx.room.session_id;
    let session = format!("{owner}:{}", expert.id);
    if let Err(error) = nola_store::conversation_access::bind_child(store, &session, owner) {
        return json!({"room_id":turn_ctx.room.id,"expert_id":expert.id,"expert_name":expert.name,
            "role":expert.role,"status":"failed","error":error.to_string(),"content":""});
    }
    if turn_ctx.policy.network_allowed { turn_ctx.suite.add_server_tools(&mut registry, turn_ctx.policy, &session, turn_ctx.cancel); }
    let controls = store.get_kv(&format!("session_draft:{owner}"));
    let meta = store.get_kv(&format!("conv_meta:{owner}"));
    if let (Ok(draft), Ok(meta)) = (controls, meta) {
        let selected = nola_engine::toolsets::conversation_toolset_ids(
            &draft.unwrap_or_default(), &meta.unwrap_or_default(),
        );
        crate::custom_tools::apply_active_toolsets(store, &mut registry, &selected);
    } else {
        registry = ToolRegistry::default();
    }
    let defaults = nola_engine::toolsets::expert_toolset_ids(settings);
    crate::custom_tools::apply_active_toolsets(store, &mut registry, &defaults);
    if let Some(allow) = nola_engine::subagents::resolve_effective_expert_tools(expert, settings) {
        registry.narrow_to(|name| allow.iter().any(|a| a == "*" || normalize_expert_tool_alias(a) == name));
    }
    let engine = AgentEngine::new(
        turn_ctx.suite.store.clone(),
        Arc::new(registry),
        caller,
    );
    let mut ctx = nola_engine::loop_runner::with_model_disclosure(
        ToolContext::new(turn_ctx.room_ws), store, turn_ctx.caller, turn_ctx.base_route,
    );
    ctx.permission_profile = turn_ctx.policy.profile;
    ctx.network_allowed = turn_ctx.policy.network_allowed;
    ctx.sandbox_mode = SandboxMode::from_env();
    ctx.cancel = Some(Arc::clone(turn_ctx.cancel));

    let cfg = AgentRunConfig {
        session_id: Some(session),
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
        force_tool_set: if expert.allowed_tools.is_empty() { ForceToolSet::Auto } else { ForceToolSet::All },
        stream: false,
        json_schema: None,
        cancel: Arc::clone(turn_ctx.cancel),
        auto_recall_memory: crate::memory::brings_memories(&turn_ctx.suite.store, Some(&turn_ctx.room.session_id)),
        inbox: None,
    };
    let backend_str = if nola_types::is_supported_external_agent(Some(&cfg.route.connection_id)) {
        nola_types::canonical_execution_backend_id(&cfg.route.connection_id)
            .unwrap_or(cfg.route.connection_id.as_str())
    } else if let Some(b) = expert.execution_backend.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        nola_types::canonical_execution_backend_id(b).unwrap_or(b)
    } else {
        "nola"
    };
    let attribution = nola_types::ReplyAttribution::resolve(
        Some(expert.id.as_str()),
        Some(expert.name.as_str()),
        Some(backend_str),
        Some(cfg.route.model.as_str()),
    );
    let mut reply = json!({
        "room_id": turn_ctx.room.id,
        "expert_id": expert.id,
        "expert_name": expert.name,
        "role": expert.role,
        "execution_backend": backend_str,
        "model_id": cfg.route.model,
        "reply_attribution": attribution,
        "content": ""
    });
    match engine.run_with_media(&ctx, user_message, turn_ctx.media.to_vec(), cfg, |_| {}) {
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

/// An addressed room message can use mentions. A chat selection is already
/// resolved and its attachments must never change the recipients.
pub enum RoomInput<'a> {
    Addressed { text: &'a str, to: Option<&'a str> },
    Selected { text: &'a str, expert_ids: &'a [String], media: &'a [MediaAttachment] },
}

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
        Self::deliver(suite, caller, base_route, policy, room_id, RoomInput::Addressed {
            text: user_message, to: target_recipient,
        }, parallel, cancel)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn deliver(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        base_route: ModelRouteConfig,
        policy: EffectivePolicy,
        room_id: &str,
        input: RoomInput<'_>,
        parallel: bool,
        cancel: Arc<AtomicBool>,
    ) -> Result<Vec<Value>, String> {
        Self::deliver_with_sources(suite, caller, base_route, policy, room_id, input, parallel, cancel, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn deliver_with_sources(
        suite: &Arc<ModulesSuite>,
        caller: Arc<dyn ModelCaller>,
        base_route: ModelRouteConfig,
        policy: EffectivePolicy,
        room_id: &str,
        input: RoomInput<'_>,
        parallel: bool,
        cancel: Arc<AtomicBool>,
        sources: Option<(&str, &ToolRegistry)>,
    ) -> Result<Vec<Value>, String> {
        let room = suite
            .get_record::<AgentRoom>(KIND_ROOM, room_id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("room '{room_id}' not found"))?;
        if sources.is_some_and(|(owner, _)| !nola_types::same_session_id(owner, &room.session_id)) {
            return Err("room_owner_mismatch".into());
        }
        let room_ws_buf = resolve_room_workspace(suite, &room)?;
        let room_ws = room_ws_buf.as_path();

        let scoped_experts = list_active_room_experts(&suite.store, &room);
        let (user_message, media, target_recipient, selected) = match input {
            RoomInput::Addressed { text, to } => {
                let selected = select_room_experts(scoped_experts, text, to)
                    .map_err(|e| format!("room '{}': {e}", room.name))?;
                (text, &[][..], to, selected)
            }
            RoomInput::Selected { text, expert_ids, media } => {
                // Preserve the user's order and fail before starting any worker
                // if a selected expert was deactivated in the meantime.
                let mut active: BTreeMap<_, _> = scoped_experts.into_iter()
                    .map(|expert| (expert.id.clone(), expert)).collect();
                let selected = expert_ids.iter().map(|id| {
                    active.remove(id).ok_or_else(|| format!("no expert in room matched recipient '{id}'"))
                }).collect::<Result<Vec<_>, _>>()?;
                if selected.is_empty() {
                    return Err("room has no participating experts".into());
                }
                let target = (selected.len() == 1).then(|| expert_ids[0].as_str());
                (text, media, target, selected)
            }
        };

        let selected = selected.iter().map(|expert| {
            nola_engine::subagents::find_callable_expert(&suite.store, &expert.id)?
                .ok_or_else(|| format!("expert '{}' no longer exists", expert.id))
        }).collect::<Result<Vec<_>, String>>()?;

        let _ = suite.store.append_event(
            &room.session_id,
            "room_user_message",
            json!({
                "room_id": room.id,
                "text": nola_types::data_tier::prompt_without_attachments(user_message),
                "target_recipient": target_recipient,
                "parallel": parallel && selected.len() > 1
            }),
            DEFAULT_MAX_EVENTS_PER_SCOPE,
        );

        let hooks = crate::local_models_plugins::load_configured_hooks(
            &suite.store,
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
            readers: sources.map(|(_, readers)| readers),
            room_ws,
            media,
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
        deferred_spec(
            "room_manage",
            "Create, list, attach conversations, manage participant lifecycle (join/rejoin/deactivate), and inspect Expert Peers and Collaboration Rooms. Its list_experts action lists stored management records. For delegation, the standalone list_experts tool lists callable experts and their tool suites.",
            json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "create_expert", "list_experts", "list_templates",
                            "create_room", "list_rooms", "attach_conversation",
                            "join", "rejoin", "deactivate", "delete_room"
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
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        match a.action() {
            "list_templates" => {
                let templates = built_in_role_templates();
                let count = templates.len();
                ok_json(
                    json!({"count": count, "templates": templates}),
                    format!("Listed {count} built-in expert role template(s)"),
                )
            }
            "create_expert" => {
                let id = a.str("id").map(str::to_owned).unwrap_or_else(new_id);
                let mut edit = json!({});
                for key in ["name", "role", "system_prompt", "model_override"] {
                    if let Some(value) = args.get(key).filter(|v| v.is_string()) {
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
                        ok_json(peer, summary)
                    }
                    Err((code, message)) => err_tool(code, message),
                }
            }
            "list_experts" => list_records_res::<ExpertPeer>(&self.suite, KIND_EXPERT, "experts", "expert peer", "room_error"),
            "create_room" => {
                let ts = now_ms();
                let room = AgentRoom {
                    id: a.str("id").map(str::to_string).unwrap_or_else(new_id),
                    name: a.str_or("name", "Agent Room").to_string(),
                    workspace_root: self.suite.workspace_root.display().to_string(),
                    participant_expert_ids: a.str_list("participant_expert_ids"),
                    session_id: new_id(),
                    created_at_ms: ts,
                    updated_at_ms: ts,
                };
                upsert_record_res(&self.suite, KIND_ROOM, &room.id, &room, format!("Created agent room '{}'", room.name), "room_error")
            }
            "list_rooms" => list_records_res::<AgentRoom>(&self.suite, KIND_ROOM, "rooms", "agent room", "room_error"),
            "attach_conversation" => {
                let room_id = match a.req_str_any(&["room_id", "id"], "room_id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let conv_id = match a.req_str("conversation_id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                match attach_conversation(&self.suite.store, room_id, conv_id) {
                    Ok(room) => ok_val(&room, format!("Attached conversation '{conv_id}' to room '{}'", room.name)),
                    Err(e) => err_tool("room_error", e),
                }
            }
            act @ ("join" | "rejoin" | "deactivate") => {
                let room_id = match a.req_str_any(&["room_id", "id"], "room_id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let expert_id = match a.req_str("expert_id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                let res = match act {
                    "join" => join_room(&self.suite.store, room_id, expert_id),
                    "rejoin" => rejoin_room(&self.suite.store, room_id, expert_id),
                    _ => deactivate_participant(&self.suite.store, room_id, expert_id),
                };
                match res {
                    Ok(room) => {
                        let msg = match act {
                            "join" => format!("Expert '{expert_id}' joined room '{}'", room.name),
                            "rejoin" => format!("Expert '{expert_id}' rejoined room '{}'", room.name),
                            _ => format!("Deactivated expert '{expert_id}' in room '{}'", room.name),
                        };
                        ok_val(&room, msg)
                    }
                    Err(e) => err_tool("room_error", e),
                }
            }
            "delete_room" => {
                let id = match a.req_str("id") {
                    Ok(v) => v,
                    Err(e) => return e,
                };
                delete_record_res(&self.suite, KIND_ROOM, id, "room", "room_error")
            }
            other => unsupported_action("room", other),
        }
    }
}
