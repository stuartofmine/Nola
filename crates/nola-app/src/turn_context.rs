// SPDX-License-Identifier: AGPL-3.0-only
//! Unified per-turn policy resolution shared across all 4 turn execution pipelines:
//! Web/HTTP SSE (`web_server/chat_sse.rs`), CLI/Host (`cli/run_turn.rs`),
//! Core FFI/JNI agent turn (`core_agent_turn.rs`), and interactive TUI (`tui.rs`).
//!
//! Calling `resolve_turn_policy` guarantees that every turn:
//! 1. Loads `SecurityPolicySnapshot` and synchronizes the process-wide PII redaction override;
//! 2. Computes `network_allowed`, `external_agents_allowed`, `enable_local_dev_tools`,
//!    `auto_recall_memory`, and `effective_permission_profile` from ONE authoritative formula.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use nola_engine::{
    AgentError, AgentEvent, AgentRunConfig, AgentRunResult, ApprovalCallback, EffectivePolicy, InteractionHub,
    UserInputCallback,
};
use nola_store::Store;
use nola_types::{ModelCapabilities, ModelProtocol, ModelRouteConfig, PermissionProfile};
use serde_json::{json, Value};

use crate::config::AppliedConfig;
use crate::json_args::JsonValueExt;
use crate::security_policy::{
    load_security_policy, SecurityPolicySnapshot, ToolDomainDecision,
};

/// Read the exact user text used by both queue binding and host admission.
pub(crate) fn chat_request_text(body: &Value) -> String {
    use crate::json_args::JsonValueExt;
    let mut raw_prompt = body.str_or(&["content", "prompt"], "").to_string();
    if raw_prompt.trim().is_empty() {
        if let Some(last_user) = body.arr_any(&["messages"])
            .and_then(|msgs| msgs.iter().rev().find(|m| m.str_any(&["role"]) == Some("user")))
        {
            if let Some(s) = last_user.str_any(&["content"]) {
                raw_prompt = s.to_string();
            } else if let Some(parts) = last_user.arr_any(&["content"]) {
                raw_prompt = parts.iter().filter_map(|p| p.str_any(&["text", "content"])).collect::<Vec<_>>().join("\n");
            }
        }
    }
    raw_prompt
}

/// Every interactive conversation uses the same delivery checks and Bot
/// resolver. Automation and orchestrator workers have their own scopes.
pub(crate) fn conversation_engine(
    store: Store, registry: Arc<nola_tools::ToolRegistry>, caller: Arc<dyn nola_engine::ModelCaller>,
) -> nola_engine::AgentEngine {
    nola_engine::AgentEngine::new(store, registry, caller)
        .with_conversation_runtime(crate::shared_conversation_runtime())
        .with_bot_context(crate::bot_conversation::engine_bot_context)
        .with_standing_context(crate::answering::blocks)
}

/// Puts the older messages of a chat into a summary, on request of its person. The model of the chat writes it; where
/// Core cannot reach that model, the summary is an extract. The same for every client, command and messenger.
pub(crate) fn compact_now(store: &Store, conversation: &str) -> Result<Value, (&'static str, String)> {
    let id = crate::runtime_state::resolve_canonical_session_id(store, conversation);
    if crate::shared_conversation_runtime().is_conversation_active(&id) {
        return Err(("active_run_in_progress", "cannot compact while a run is active".into()));
    }
    let session = store.get_session(&id).map_err(|e| ("storage_error", e.to_string()))?;
    // Another model must not read a chat only because its own cannot be reached.
    let route = crate::conversation_model::stored_route(store, &crate::config::load_active_config(store), session.as_ref()).ok();
    let (client, route) = match route {
        Some(mut route) => {
            crate::config::ensure_fresh_route_credentials(store, &mut route);
            (nola_llm::LlmClient::new(120).ok(), Some(route))
        }
        None => (None, crate::conversation_model::context_route(store, None, session.as_ref())),
    };
    let mut report = nola_engine::compact_session_now(store, client.as_ref(), route.as_ref(), &id).map_err(|e| ("compaction_error", e))?;
    let [before, after] = ["before_messages", "after_messages"].map(|key| report[key].as_u64().unwrap_or_default());
    let usage = crate::daemon::context::build_context_usage_json(store, &id, report["checkpoint_revision"].as_i64().unwrap_or_default());
    report["context"] = json!({
        "used_tokens": usage["used_tokens"], "context_window_tokens": usage["context_window_tokens"], "usage_percent": usage["usage_percent"],
        "replaced_item_count": before.saturating_sub(after), "remaining_item_count": after,
    });
    Ok(report)
}

/// Canonical per-turn resolved policy derived from `SecurityPolicySnapshot`,
/// `AppliedConfig`, and per-conversation `runtime_state`.
#[derive(Debug, Clone)]
pub struct ResolvedTurnPolicy {
    pub security_policy: SecurityPolicySnapshot,
    pub network_allowed: bool,
    pub external_agents_allowed: bool,
    pub enable_local_dev_tools: bool,
    pub auto_recall_memory: bool,
    pub effective_permission_profile: PermissionProfile,
}

/// Resolve the authoritative per-turn policy for any turn execution pipeline.
///
/// - Loads `security_policy::load_security_policy(store, cfg)` (which also syncs
///   `nola_llm::set_pii_redaction_mode_override`).
/// - Combines `cfg.network_policy != "deny"` AND
///   `security_policy.tool_policy.domain_policies.network != Deny`.
/// - Derives `external_agents_allowed` from
///   `security_policy.tool_policy.domain_policies.external_agents != Deny`.
/// - Derives `enable_local_dev_tools` from
///   `security_policy.tool_policy.enable_local_dev_tools`.
/// - Resolves `auto_recall_memory` from `explicit_auto_recall` (when supplied) or
///   `nola_modules::memory::brings_memories`.
/// - Resolves `effective_permission_profile` consistently with `runtime_state` and
///   `security_policy.tool_policy.default_permission_profile`.
pub fn resolve_turn_policy(
    store: &Store,
    cfg: &AppliedConfig,
    conv_id: Option<&str>,
    explicit_auto_recall: Option<bool>,
    explicit_permission_override: Option<PermissionProfile>,
) -> ResolvedTurnPolicy {
    let mut policy = configured_turn_policy(store, cfg, conv_id, explicit_auto_recall);
    policy.effective_permission_profile = match conv_id {
        Some(id) => session_permission(store, id, policy.effective_permission_profile, explicit_permission_override)
            .unwrap_or(PermissionProfile::Cautious),
        None => explicit_permission_override.unwrap_or(policy.effective_permission_profile),
    };
    policy
}

/// Entry points that can report a storage failure must stop before admitting
/// a turn. An initial choice only seeds an unset session. An explicit change
/// is applied once, never replayed after a second client has updated it.
pub(crate) fn resolve_session_turn_policy(
    store: &Store,
    cfg: &AppliedConfig,
    id: &str,
    explicit_auto_recall: Option<bool>,
    initial: Option<PermissionProfile>,
    explicit: Option<PermissionProfile>,
) -> Result<ResolvedTurnPolicy, nola_store::StoreError> {
    let mut policy = configured_turn_policy(store, cfg, Some(id), explicit_auto_recall);
    policy.effective_permission_profile = session_permission(
        store, id, initial.unwrap_or(policy.effective_permission_profile), explicit,
    )?;
    Ok(policy)
}

fn session_permission(
    store: &Store, id: &str, initial: PermissionProfile, explicit: Option<PermissionProfile>,
) -> Result<PermissionProfile, nola_store::StoreError> {
    match explicit {
        Some(value) => crate::runtime_state::override_permission_profile_for_turn(store, id, value),
        None => crate::runtime_state::permission_profile_for_turn(store, id, initial),
    }
}

fn configured_turn_policy(
    store: &Store, cfg: &AppliedConfig, conv_id: Option<&str>, explicit_auto_recall: Option<bool>,
) -> ResolvedTurnPolicy {
    let security_policy = load_security_policy(store, cfg);

    let cfg_allows_network = !cfg
        .network_policy
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("deny"));
    let network_allowed = cfg_allows_network
        && security_policy.tool_policy.domain_policies.network != ToolDomainDecision::Deny;

    let external_agents_allowed =
        security_policy.tool_policy.domain_policies.external_agents != ToolDomainDecision::Deny;

    let enable_local_dev_tools = security_policy.tool_policy.enable_local_dev_tools;

    let auto_recall_memory = explicit_auto_recall.unwrap_or_else(|| nola_modules::memory::brings_memories(store, conv_id));

    // The security page saves its default profile here too.
    let has_saved_profile = store.get_kv("agent_settings").ok().flatten().is_some_and(|v| {
        v.get("permission_profile").or_else(|| v.get("permissionProfile")).and_then(Value::as_str)
            .is_some_and(|profile| !profile.trim().is_empty())
    });
    let env_profile = std::env::var("NOLA_PERMISSION_PROFILE")
        .ok()
        .and_then(|s| PermissionProfile::parse_strict(&s).ok());
    let default_profile = if has_saved_profile {
        PermissionProfile::parse_strict(&security_policy.tool_policy.default_permission_profile)
            .unwrap_or(PermissionProfile::WorkspaceAuto)
    } else {
        env_profile.unwrap_or_else(|| {
            PermissionProfile::parse_strict(&security_policy.tool_policy.default_permission_profile)
                .unwrap_or(PermissionProfile::WorkspaceAuto)
        })
    };

    ResolvedTurnPolicy {
        security_policy,
        network_allowed,
        external_agents_allowed,
        enable_local_dev_tools,
        auto_recall_memory,
        effective_permission_profile: default_profile,
    }
}

/// Gate external agent execution against the resolved security policy.
pub fn ensure_external_agent_allowed(policy: &ResolvedTurnPolicy) -> Result<(), String> {
    if policy.external_agents_allowed {
        Ok(())
    } else {
        Err(
            "external_agents_denied: External agent execution is disabled by security policy."
                .into(),
        )
    }
}

/// Resolve explicit expert references against the local directory. A selected ID
/// takes precedence over a display name, which need not be unique.
pub(crate) fn expert_blocks<'a>(
    store: &Store,
    selections: impl Iterator<Item = &'a serde_json::Value>,
    prompt: &str,
    include_directory: bool,
) -> Result<Vec<nola_types::FrozenSystemBlock>, String> {
    use crate::json_args::JsonValueExt;
    use nola_engine::subagents::is_callable_expert_record;
    use nola_types::FrozenSystemBlock;
    use serde_json::Value;

    let mut ids = BTreeSet::new();
    let mut names: BTreeSet<_> = nola_modules::parse_expert_mentions(prompt)
        .into_iter().map(|name| name.to_lowercase()).collect();
    for sel in selections {
        if let Some(id) = sel.as_str().or_else(|| sel.str_non_empty(&["agent_id", "agentId", "expert_id", "id"])) {
            ids.insert(id.trim());
        } else if let Some(name) = sel.str_non_empty(&["name", "display_name", "label"]) {
            names.insert(name.trim_start_matches('@').to_lowercase());
        }
    }
    let records = if include_directory || !names.is_empty() {
        store.list_module_records::<Value>("expert_peer").map_err(|e| e.to_string())?
    } else {
        let mut records = Vec::new();
        for id in &ids {
            if let Some(v) = store.get_module_record::<Value>("expert_peer", id).map_err(|e| e.to_string())? {
                records.push(v);
            }
        }
        records
    };
    let mut directory = Vec::new();
    let mut active = Vec::new();
    for rec in records.iter().filter(|v| is_callable_expert_record(v)) {
        let Some(name) = rec.str_non_empty(&["name"]) else { continue };
        let Some(id) = rec.str_non_empty(&["id"]) else { continue };
        let role = rec.str_or(&["role"], "specialist");
        let desc = rec.str_or(&["description"], "").trim();
        let entry = format!("@{name} (id={id}, role={role}) {desc}");
        if include_directory && directory.len() < 32 {
            let mut extras = Vec::new();
            let backend = nola_engine::expert_executor::read_expert_backend(rec);
            if !backend.eq_ignore_ascii_case("nola") {
                extras.push(format!("backend={backend}"));
            }
            if let Some(model) = nola_engine::subagents::expert_model_override(rec) {
                extras.push(format!("model={model}"));
            }
            let tools = rec.arr_any(&["allowed_tools"]).map(Vec::as_slice).unwrap_or_default();
            extras.push(format!("tools={}", serde_json::json!(tools)));
            let line = format!("- {entry} {}", extras.join(" "));
            directory.push(line.chars().take(512).collect::<String>());
        }
        if ids.contains(id) || names.contains(&name.to_lowercase()) {
            let persona = rec.str_non_empty(&["system_prompt"])
                .or_else(|| rec.pointer("/defaults/systemPrompt").and_then(Value::as_str))
                .unwrap_or("").trim();
            active.push(format!("### {entry}\n{persona}"));
        }
    }
    let mut blocks = Vec::new();
    if !directory.is_empty() {
        blocks.push(FrozenSystemBlock {
            id: "saved_experts_directory".into(),
            text: format!("Saved Nola experts (delegate_expert when available):\n{}", directory.join("\n")),
        });
    }
    if include_directory {
        blocks.push(FrozenSystemBlock {
            id: "execution_targets_summary".into(),
            text: crate::config::execution_targets_prompt_summary(store),
        });
    }
    if !active.is_empty() {
        blocks.push(FrozenSystemBlock {
            id: "active_expert_mentions".into(),
            text: format!("Use these selected expert personas. Delegate only when helpful and permitted:\n{}", active.join("\n")),
        });
    }
    Ok(blocks)
}

pub(crate) fn delegation_block(selection: serde_json::Value) -> nola_types::FrozenSystemBlock {
    nola_types::FrozenSystemBlock {
        id: "active_expert_mentions".into(),
        text: format!("Selected experts: {selection}. Delegate the requested work to each via delegate_expert using the ID as expert_name. Answer using their results. Report any unavailable expert or failed delegation."),
    }
}

/// Build the placeholder `ModelRouteConfig` used when a turn executes through an external CLI backend.
pub(crate) fn external_backend_route(
    backend_id: String,
    model: String,
    reasoning_effort: Option<String>,
) -> ModelRouteConfig {
    ModelRouteConfig {
        connection_id: backend_id,
        endpoint: String::new(),
        protocol: ModelProtocol::OpenAiChat,
        model,
        api_key: String::new(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: None,
        temperature: None,
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort,
        prompt_cache_key: None,
        headers: Default::default(),
        data_tier: None, generation: Default::default(),
    }
}

/// The rules of a turn. An external agent asks these directly. A run of the engine reads the saved
/// rules and limits again by itself.
pub(crate) fn hydrate_effective_policy(
    store: &Store,
    workspace: &Path,
    user_home: Option<&Path>,
    turn_policy: &ResolvedTurnPolicy,
    network_allowed: bool,
    plan_mode: bool,
) -> EffectivePolicy {
    let profile = turn_policy.effective_permission_profile;
    let trusted = profile == PermissionProfile::AllowAll;
    let mut policy = EffectivePolicy::load(
        workspace,
        user_home,
        trusted,
        Some(profile),
        network_allowed,
    );
    if plan_mode {
        policy = policy.with_plan_mode(true);
    }
    policy.network_allowed = network_allowed;
    crate::web_api::apply_store_user_permission_rules(store, &mut policy);
    policy.apply_saved_limits(store);
    policy
}

fn build_external_agent_history_prompt(
    store: &Store,
    conv_id: &str,
    prompt: &str,
    has_existing_session: bool,
    last_synced_seq: i64,
) -> String {
    const MAX_MESSAGES: usize = 24;
    const MAX_CHARS: usize = 24_000;

    let latest_seq = store.latest_event_sequence(conv_id).unwrap_or(0);
    if latest_seq <= 0 {
        return prompt.to_string();
    }
    let start_seq = if has_existing_session && last_synced_seq > 0 {
        last_synced_seq.saturating_add(1)
    } else {
        latest_seq.saturating_sub(4_000).max(1)
    };
    if start_seq > latest_seq {
        return prompt.to_string();
    }
    let Ok(events) = store.read_event_range(conv_id, start_seq, 4_000) else {
        return prompt.to_string();
    };

    let mut turns: Vec<(&'static str, String)> = Vec::new();
    for ev in &events {
        let role = match ev.kind.as_str() {
            "chat_user" | "user_message" => "User",
            "chat_assistant" | "assistant_message" => "Assistant",
            _ => continue,
        };
        let Some(content) = ev
            .payload
            .get("content")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        turns.push((role, content.to_string()));
    }

    // The question of this turn is already stored. The prompt has it, perhaps with files below it.
    if turns.last().is_some_and(|(role, content)| *role == "User" && prompt.contains(content.as_str())) { turns.pop(); }

    if turns.is_empty() {
        return prompt.to_string();
    }

    let mut selected: Vec<String> = Vec::new();
    let mut total_chars = 0usize;
    for (role, content) in turns.iter().rev().take(MAX_MESSAGES) {
        let remaining = MAX_CHARS.saturating_sub(total_chars);
        if remaining < 32 {
            break;
        }
        let header_len = role.len() + 2;
        let max_body = remaining.saturating_sub(header_len);
        let body: String = if content.chars().count() > max_body {
            let truncated: String = content.chars().take(max_body.saturating_sub(3)).collect();
            format!("{truncated}...")
        } else {
            content.clone()
        };
        let entry = format!("{role}: {body}");
        total_chars = total_chars.saturating_add(entry.chars().count() + 2);
        selected.push(entry);
    }
    selected.reverse();

    if selected.is_empty() {
        return prompt.to_string();
    }

    let tag = if has_existing_session {
        "conversation_history_since_last_turn"
    } else {
        "conversation_history"
    };
    format!("<{tag}>\n{}\n</{tag}>\n\n{prompt}", selected.join("\n\n"))
}

/// Execute an external agent backend turn (`codex`, `claude_code`, `antigravity`, `opencode`)
/// with canonical session-id persistence, usage recording, and `AgentEvent` forwarding.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_external_agent_as_engine_turn<F>(
    store: &Store,
    conv_id: &str,
    backend: &str,
    prompt: &str,
    recall_query: &str,
    workspace: &Path,
    model: Option<&str>,
    reasoning_effort: Option<&str>,
    permissions: &crate::agent_permissions::AgentPermissions,
    cancel: &Arc<AtomicBool>,
    emit_turn_completed: bool,
    mut on_event: F,
) -> Result<(AgentRunResult, Option<String>), AgentError>
where
    F: FnMut(AgentEvent),
{
    let saved = nola_engine::loop_runner::ExternalSessionTurn::begin(store, conv_id, cancel, prompt)?;
    crate::execution_backends::hydrate_external_provider_env_policies(store);
    let chosen_model = crate::execution_backends::turn_model(backend, model);
    let model = chosen_model.as_deref();
    let initial_model = model.unwrap_or(backend).to_string();
    let now = nola_types::now_ms();
    let admitted = store.with_write_tx(|tx| {
        if cancel.load(std::sync::atomic::Ordering::Acquire)
            || tx.conversation_deleted(conv_id)?
        {
            return Ok(false);
        }
        let mut sess = match tx.get_session(conv_id)? {
            Some(existing) => existing,
            None => {
                nola_types::Session {
                    id: conv_id.to_owned(),
                    title: String::new(),
                    workspace_root: workspace.to_string_lossy().to_string(),
                    model_connection: None,
                    model_id: Some(initial_model.clone()),
                    created_at_ms: now,
                    updated_at_ms: now,
                }
            }
        };
        if let Some(new_title) = nola_engine::conversation_title::auto_title_if_placeholder(
            tx,
            conv_id,
            Some(&sess.title),
            prompt,
        )? {
            if !new_title.is_empty() && new_title != sess.title {
                sess.title = new_title;
            }
        }
        sess.updated_at_ms = now;
        tx.upsert_session(&sess)?;
        Ok(true)
    })?;
    if !admitted { return Err(AgentError::Cancelled); }
    on_event(AgentEvent::SessionStarted {
        session_id: conv_id.to_string(),
        model: initial_model,
    });

    // Core follows the agent through edits and lost conversations. A chat from before Core did has the
    // session that its client noted.
    let (mut session, last_synced_seq) = match store.agent_session(conv_id, backend)? {
        Some(known) => known,
        None => {
            let meta = store.get_kv(&crate::web_api::session_meta_key(conv_id))?.unwrap_or_default();
            (meta["externalExecutionSessions"][backend].as_str().and_then(nola_store::AgentSession::whole), 0)
        }
    };
    let seen_seq = store.latest_event_sequence(conv_id).unwrap_or(0);

    let mut effective_prompt = build_external_agent_history_prompt(
        store,
        conv_id,
        prompt,
        session.is_some(),
        last_synced_seq,
    );
    effective_prompt.insert_str(0, &crate::answering::for_agent(store, conv_id, session.is_some()));
    if let Some(bot_block) = crate::bot_conversation::external_bot_context(store, conv_id, recall_query, &effective_prompt) {
        effective_prompt = format!("{}\n\n{effective_prompt}", bot_block.text);
    }

    const NOLA_MCP_HOST_GUIDANCE: &str = "[Nola Host Context]\nYou are running inside Nola with the local `nola` MCP server connected. Because this CLI process exits after the turn, you MUST use the tools exposed by the `nola` MCP server (prefixed by your CLI's MCP namespace) for Nola-managed capabilities: `automation_manage` for recurring or one-shot scheduled tasks/reminders, `memory_save`/`memory_search` for long-term memory, `data_source_manage`/`document_search` for data sources, `goal_manage`/`sop_manage` for goals/SOPs, `messaging_manage` for messaging channels, `bot_memory_write` for Bot memory, `browser` for Nola's Chrome Native Browser Bridge (`target=\"attached\"`) or managed browser, `dispatch_external_work`/`verify_work`/`list_execution_targets` for multi-agent/node orchestration, `generate_image` for image generation, `generate_video` for video generation, macOS Calendar/Reminders/Notes (`search_calendar_events`/`create_calendar_event`, `search_reminders`/`create_reminder`/`update_reminder`, `search_notes`/`create_note`/`append_note`), and any user-configured third-party/plugin MCP tools forwarded through `nola` — instead of any CLI-local ephemeral automation or memory tools.\n[/Nola Host Context]\n\n";
    let mut reported_model = model.map(ToString::to_string);
    let enable_mcp_bridge = crate::execution_backends::conversation_mcp_bridge_enabled(store, conv_id);
    if enable_mcp_bridge {
        effective_prompt = format!("{NOLA_MCP_HOST_GUIDANCE}{effective_prompt}");
    }
    let db_path = store.database_path().ok().flatten();
    use crate::external_pty::Channel;
    let recorder = crate::external_pty::record_external_turn_start(
        store,
        conv_id,
        backend,
        workspace,
        &format!("{backend} ({})", model.unwrap_or("default")),
        session.as_ref().map(|s| s.id.as_str()),
    );
    let emitted_turn_activity = std::sync::atomic::AtomicBool::new(false);
    let mut run_prompt = effective_prompt.clone();
    let mut attempt_turn = |session: Option<&nola_store::AgentSession>, prompt_text: &str| {
        let mut open_tools: Vec<(String, String)> = Vec::new();
        let run_res = crate::execution_backends::run_external_agent_turn(
            backend,
            prompt_text,
            workspace,
            db_path.as_deref(),
            Some(conv_id),
            model,
            reasoning_effort,
            session,
            enable_mcp_bridge,
            permissions,
            cancel,
            |ev| match ev {
                crate::execution_backends::ExternalAgentStreamEvent::TextDelta(delta) => {
                    if !delta.is_empty() {
                        emitted_turn_activity.store(true, std::sync::atomic::Ordering::Release);
                        recorder.delta(Channel::Output, &delta);
                        on_event(AgentEvent::TextDelta { delta });
                    }
                }
                crate::execution_backends::ExternalAgentStreamEvent::ReasoningDelta(delta) => {
                    if !delta.is_empty() {
                        recorder.delta(Channel::Reasoning, &delta);
                        on_event(AgentEvent::ReasoningDelta { delta });
                    }
                }
                crate::execution_backends::ExternalAgentStreamEvent::ToolStarted {
                    call_id,
                    name,
                    arguments,
                } => {
                    // Tools can run before any prose is streamed. A lost
                    // session after this point is unsafe to replay.
                    emitted_turn_activity.store(true, std::sync::atomic::Ordering::Release);
                    if !open_tools.iter().any(|(id, _)| id == &call_id) {
                        open_tools.push((call_id.clone(), name.clone()));
                    }
                    recorder.delta(Channel::Output, &format!("\n[tool start] {name}\n"));
                    on_event(AgentEvent::ToolStarted {
                        call_id,
                        name,
                        arguments,
                    });
                }
                crate::execution_backends::ExternalAgentStreamEvent::ToolFinished {
                    call_id,
                    name,
                    output,
                    is_error,
                    cancelled,
                } => {
                    emitted_turn_activity.store(true, std::sync::atomic::Ordering::Release);
                    open_tools.retain(|(id, _)| id != &call_id);
                    recorder.delta(
                        if is_error || cancelled { Channel::Error } else { Channel::Output },
                        &format!("\n[tool done] {name}\n"),
                    );
                    on_event(AgentEvent::ToolFinished {
                        call_id,
                        name,
                        is_error: is_error || cancelled,
                        cancelled,
                        summary: output,
                        effects: Vec::new(),
                        full_output_ref: None,
                    });
                }
                crate::execution_backends::ExternalAgentStreamEvent::Diagnostic(msg) => {
                    if !msg.is_empty() {
                        recorder.delta(Channel::Output, &msg);
                    }
                }
                crate::execution_backends::ExternalAgentStreamEvent::SessionStarted(sid) => {
                    recorder.session(&sid);
                    let _ = store.remember_agent_session(conv_id, backend, &sid, last_synced_seq, seen_seq, None);
                }
                crate::execution_backends::ExternalAgentStreamEvent::ModelReported(m) => {
                    if reported_model.is_none() {
                        reported_model = Some(m);
                    }
                }
                crate::execution_backends::ExternalAgentStreamEvent::Error(err) => {
                    recorder.delta(Channel::Error, &err);
                }
                crate::execution_backends::ExternalAgentStreamEvent::Retrying(notice) => on_event(AgentEvent::ModelRetry(notice)),
                crate::execution_backends::ExternalAgentStreamEvent::Rewind { text, reasoning } => {
                    recorder.delta(Channel::Output, "\n[the connection broke, starting again]\n");
                    on_event(AgentEvent::StreamReset);
                    if !reasoning.is_empty() { on_event(AgentEvent::ReasoningDelta { delta: reasoning }); }
                    if !text.is_empty() { on_event(AgentEvent::TextDelta { delta: text }); }
                }
                _ => {}
            },
        );
        let cancelled = cancel.load(std::sync::atomic::Ordering::Acquire)
            || run_res.as_ref().is_ok_and(|res| res.cancelled);
        // Close the live row on every exit. A clean process exit cannot
        // attest to an individual call. Explicit results (including empty
        // ones) already removed their IDs and must never be overwritten.
        for (call_id, name) in open_tools {
            on_event(AgentEvent::ToolFinished {
                call_id,
                name,
                is_error: true,
                cancelled,
                summary: String::new(),
                effects: Vec::new(),
                full_output_ref: None,
            });
        }
        run_res
    };
    let res = match attempt_turn(session.as_ref(), &run_prompt) {
        Ok(r) => r,
        Err(msg)
            if session.is_some()
                && !emitted_turn_activity.load(std::sync::atomic::Ordering::Acquire)
                && !cancel.load(std::sync::atomic::Ordering::Acquire)
                && crate::execution_backends::session_is_gone(&msg) =>
        {
            // Begin a new conversation and tell the agent what this chat says.
            session = None;
            run_prompt = build_external_agent_history_prompt(store, conv_id, prompt, false, 0);
            run_prompt.insert_str(0, &crate::answering::for_agent(store, conv_id, false));
            if let Some(bot_block) =
                crate::bot_conversation::external_bot_context(store, conv_id, recall_query, &run_prompt)
            {
                run_prompt = format!("{}\n\n{run_prompt}", bot_block.text);
            }
            if enable_mcp_bridge {
                run_prompt = format!("{NOLA_MCP_HOST_GUIDANCE}{run_prompt}");
            }
            attempt_turn(None, &run_prompt).map_err(|retry_msg| {
                recorder.finish(1, &retry_msg);
                AgentError::Llm(classify_external_cli_error(retry_msg))
            })?
        }
        Err(msg) => {
            recorder.finish(1, &msg);
            return Err(AgentError::Llm(classify_external_cli_error(msg)));
        }
    };
    recorder.finish(
        if res.cancelled { 130 } else { 0 },
        if res.cancelled { "cancelled" } else { "completed" },
    );

    saved.finish(prompt, &res.final_text, &res.usage)?;
    if let Some(m) = res.reported_model {
        reported_model = Some(m);
    }
    if let Some(sid) = res.session_id.as_deref().or(session.as_ref().filter(|s| s.at.is_none()).map(|s| s.id.as_str())) {
        // Callers append `chat_assistant` immediately after this function returns, so advancing
        // `last_synced_seq` by 1 when an assistant reply will be persisted marks both this turn's
        // `chat_user` and `chat_assistant` as synced without skipping future turns.
        let current_seq = store.latest_event_sequence(conv_id).unwrap_or(0);
        let synced_seq = if !res.cancelled || !res.final_text.trim().is_empty() {
            current_seq.saturating_add(1)
        } else {
            current_seq
        };
        // Never pin a rollback mark at `chat_user`'s seq for a cancelled attempt, so
        // Regenerate rewinds before the cancelled turn rather than resuming on aborted tool state.
        let reached_mark = if res.cancelled { None } else { res.reached.as_deref() };
        let _ = store.remember_agent_session(conv_id, backend, sid, synced_seq, synced_seq, reached_mark);
    }
    if emit_turn_completed {
        on_event(AgentEvent::TurnCompleted {
            session_id: conv_id.to_string(),
            steps: 1,
            usage: res.usage.clone(),
            final_text: res.final_text.clone(),
            stop_reason: None,
            cancelled: res.cancelled,
            status: res.cancelled.then(|| "cancelled".to_string()),
        });
    }
    Ok((
        AgentRunResult {
            session_id: conv_id.to_string(),
            final_text: res.final_text,
            steps: 1,
            usage: res.usage,
            effects: Vec::new(),
            tool_media: Vec::new(),
            cancelled: res.cancelled,
            stop_reason: None,
            verification: None,
        },
        reported_model,
    ))
}

/// Parameters passed to the transport-specific approval request publisher.
pub(crate) struct ApprovalPublishContext<'a> {
    pub request_id: &'a str,
    pub tool_name: &'a str,
    pub target_key: &'a str,
    pub review_args: &'a Value,
    pub reason: &'a str,
    pub meta: &'a nola_engine::ApprovalMetadata,
    pub expires_at_ms: i64,
}

/// Build an `ApprovalCallback` backed by the authoritative `InteractionHub` with FIFO admission,
/// double-checked session grants, redaction, and persistent session target approval.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_hub_approval_callback<FReq, FRes>(
    store: Store,
    hub: Arc<InteractionHub>,
    conversation_id: String,
    run_id: Option<String>,
    workspace: PathBuf,
    request_prefix: String,
    timeout: Duration,
    cancel: Arc<AtomicBool>,
    extra_abort: Option<Arc<AtomicBool>>,
    emit_request: FReq,
    on_resolved: FRes,
) -> ApprovalCallback
where
    FReq: Fn(&ApprovalPublishContext<'_>) -> bool + Send + Sync + 'static,
    FRes: Fn(&str, &str, bool, bool) + Send + Sync + 'static,
{
    let admission = Mutex::new(());
    let timeout_ms = timeout.as_millis().min(i64::MAX as u128) as i64;
    Arc::new(move |spec, args, reason| {
        let is_aborted = || {
            cancel.load(Ordering::SeqCst)
                || extra_abort
                    .as_ref()
                    .is_some_and(|f| f.load(Ordering::SeqCst))
        };
        if is_aborted() {
            return false;
        }
        let tool_name = &spec.schema.name;
        let Ok(live_ws) = approval_workspace(&workspace) else { return false };
        let target_key =
            nola_engine::approval_target_key_for_workspace(tool_name, args, &live_ws);
        let active_profile =
            crate::web_api::effective_conversation_permission_profile(&store, &conversation_id);
        let meta =
            nola_engine::classify_approval_metadata_for_profile(tool_name, args, reason, active_profile);
        let req_id = format!("{request_prefix}{}", nola_types::new_id());
        let expires_at_ms = nola_types::now_ms() + timeout_ms;
        let (review_args, redacted) = nola_engine::approval_review_args(tool_name, args, reason);
        let review_reason = nola_llm::PrivacyRedactor::redact_text(reason);

        let rx = {
            let _guard = admission.lock().unwrap();
            if is_aborted() {
                return false;
            }
            if meta.allow_session_grant
                && hub.has_session_grant(&conversation_id, tool_name, &target_key)
            {
                return true;
            }
            let rx = hub.register_scoped_approval_for_run(
                req_id.clone(),
                conversation_id.clone(),
                run_id.clone(),
                tool_name.clone(),
                target_key.clone(),
                reason.to_string(),
                args.clone(),
                expires_at_ms,
                active_profile,
            );
            // A parallel approval can land between lookup and registration.
            if meta.allow_session_grant
                && hub.has_session_grant(&conversation_id, tool_name, &target_key)
            {
                hub.remove_interaction(&conversation_id, &req_id);
                return !is_aborted();
            }
            let pub_ctx = ApprovalPublishContext {
                request_id: &req_id,
                tool_name,
                target_key: &target_key,
                review_args: &review_args,
                reason: &review_reason,
                meta: &meta,
                expires_at_ms,
            };
            if !emit_request(&pub_ctx) {
                hub.remove_interaction(&conversation_id, &req_id);
                return false;
            }
            rx
        };

        let deadline = Instant::now() + timeout;
        let mut timed_out_or_cancelled = false;
        use nola_engine::ApprovalResolution;
        let resolution = loop {
            if is_aborted() {
                timed_out_or_cancelled = true;
                break ApprovalResolution::Deny;
            }
            match rx.recv_timeout(Duration::from_millis(60)) {
                Ok(value) => break value,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline {
                        timed_out_or_cancelled = true;
                        break ApprovalResolution::Deny;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    timed_out_or_cancelled = true;
                    break ApprovalResolution::Deny;
                }
            }
        };
        hub.remove_interaction(&conversation_id, &req_id);
        let decision = resolution.is_allowed() && !is_aborted();
        // A late reply cannot retarget a grant to a newly selected workspace.
        // Recheck path resolution in case a symlink changed during review.
        if decision && resolution.grants_session()
            && !redacted
            && nola_engine::approval_target_key_for_workspace(tool_name, args, &live_ws) == target_key
            && meta.allow_session_grant
            && hub.has_session_grant(&conversation_id, tool_name, &target_key)
        {
            if resolution == ApprovalResolution::AllowAlways {
                crate::web_api::persist_always_allow_rule_with_context(
                    &store, &live_ws, tool_name, args, reason, active_profile,
                );
            }
            let _ = nola_engine::policy::persist_session_target_approval(
                &store,
                &conversation_id,
                &live_ws,
                tool_name,
                args,
                reason,
            );
        }
        on_resolved(&req_id, tool_name, decision, timed_out_or_cancelled);
        decision
    })
}

/// Build a `UserInputCallback` backed by the authoritative `InteractionHub`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_hub_question_callback<FReq, FRes>(
    hub: Arc<InteractionHub>,
    conversation_id: String,
    run_id: Option<String>,
    timeout: Duration,
    with_expires_at: bool,
    cancel: Arc<AtomicBool>,
    extra_abort: Option<Arc<AtomicBool>>,
    emit_request: FReq,
    on_resolved: FRes,
) -> UserInputCallback
where
    FReq: Fn(&str, &str, &[String]) + Send + Sync + 'static,
    FRes: Fn(&str, Option<&str>, bool) + Send + Sync + 'static,
{
    let timeout_ms = timeout.as_millis().min(i64::MAX as u128) as i64;
    Arc::new(move |question, options| {
        let is_aborted = || {
            cancel.load(Ordering::SeqCst)
                || extra_abort
                    .as_ref()
                    .is_some_and(|f| f.load(Ordering::SeqCst))
        };
        if is_aborted() {
            return None;
        }
        let req_id = nola_types::new_id();
        let expires = with_expires_at.then(|| nola_types::now_ms() + timeout_ms);
        let rx = hub.register_question_for_run(
            req_id.clone(),
            conversation_id.clone(),
            run_id.clone(),
            question.to_string(),
            options.to_vec(),
            expires,
        );
        emit_request(&req_id, question, options);
        let deadline = Instant::now() + timeout;
        let mut timed_out_or_cancelled = false;
        let answer = loop {
            if is_aborted() {
                timed_out_or_cancelled = true;
                break None;
            }
            match rx.recv_timeout(Duration::from_millis(80)) {
                Ok(ans) => break ans,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline {
                        timed_out_or_cancelled = true;
                        break None;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    timed_out_or_cancelled = true;
                    break None;
                }
            }
        };
        hub.remove_interaction(&conversation_id, &req_id);
        on_resolved(&req_id, answer.as_deref(), timed_out_or_cancelled);
        answer
    })
}

/// A missing or moved project must never redirect a scoped action into the Host's cwd.
pub(crate) fn checked_workspace(path: &Path) -> Result<PathBuf, (&'static str, String)> {
    path.canonicalize()
        .ok()
        .filter(|root| root.is_dir())
        .ok_or_else(|| ("not_found", "workspace_unavailable".into()))
}

fn checked_session_workspace(
    _store: &Store, session: &nola_types::Session, _admitted: &Path,
) -> Result<PathBuf, (&'static str, String)> {
    let saved = Path::new(&session.workspace_root);
    #[cfg(target_os = "ios")]
    if saved != _admitted && nola_modules::ios_workspace::is_app_root(_admitted) {
        use nola_modules::ios_workspace;
        // A data-container UUID can change without changing this database.
        // Never redirect arbitrary projects under the app directory.
        if saved.as_os_str().is_empty() || ios_workspace::is_app_root(saved) {
            return checked_workspace(_admitted);
        }
        if ios_workspace::bot_app_root(saved).is_some_and(|app| app != _admitted) {
            // The session and its live Bot binding must agree on the exact
            // directory, even if a document edit has already moved the Bot.
            if let Some(bot) = crate::bot_conversation::conversation_bot_record(_store, &session.id) {
                let target = checked_workspace(Path::new(&bot.workspace_path))?;
                let bots = checked_workspace(_admitted)?.join("bots");
                if target.parent() == Some(bots.as_path()) && target.file_name() == saved.file_name() {
                    return Ok(target);
                }
            }
            return Err(("not_found", "workspace_unavailable".into()));
        }
    }
    checked_workspace(saved)
}

pub(crate) fn session_workspace(
    store: &Store, id: &str, admitted: &Path,
) -> Result<PathBuf, (&'static str, String)> {
    let session = crate::runtime_state::get_session_case_insensitive(store, id)
        .map_err(|e| ("storage_error", e.to_string()))?
        .ok_or_else(|| ("not_found", "conversation_not_found".to_owned()))?;
    checked_session_workspace(store, &session, admitted)
}

/// Unbound / newly-created conversations inherit the admitted workspace. An explicit
/// binding remains authoritative even after the original directory goes away.
pub(crate) fn turn_workspace(
    store: &Store, session: Option<&nola_types::Session>, admitted: &Path,
) -> Result<PathBuf, (&'static str, String)> {
    match session.filter(|s| !s.workspace_root.is_empty()) {
        Some(session) => checked_session_workspace(store, session, admitted),
        None => checked_workspace(admitted),
    }
}

pub(crate) fn live_turn_workspace(
    store: &Store, id: &str, admitted: &Path,
) -> Result<PathBuf, (&'static str, String)> {
    let session = crate::runtime_state::get_session_case_insensitive(store, id)
        .map_err(|e| ("storage_error", e.to_string()))?;
    turn_workspace(store, session.as_ref(), admitted)
}

/// Prefer the actual tool's workspace, including nested and switched workspaces.
/// Callbacks outside middleware inherit only their original turn's admitted root.
pub(crate) fn approval_workspace(admitted: &Path) -> Result<PathBuf, (&'static str, String)> {
    checked_workspace(nola_engine::middleware::approval_workspace().as_deref().unwrap_or(admitted))
}

/// Attach canonical `model_id`, `execution_backend`, `expert_id`, `expert_name`, and
/// `reply_attribution` fields onto a persisted assistant message payload.
pub(crate) fn apply_reply_attribution_fields(
    payload: &mut Value,
    model_id: Option<&str>,
    include_legacy_model: bool,
    execution_backend: Option<&str>,
    expert_id: Option<&str>,
    expert_name: Option<&str>,
) {
    let attribution =
        nola_types::ReplyAttribution::resolve(expert_id, expert_name, execution_backend, model_id);
    if let Some(m) = model_id {
        payload["model_id"] = json!(m);
        if include_legacy_model {
            payload["model"] = json!(m);
        }
    }
    if let Some(backend) = execution_backend {
        payload["execution_backend"] = json!(backend);
    }
    if let Some(exp_id) = expert_id {
        payload["expert_id"] = json!(exp_id);
    }
    if let Some(exp_name) = expert_name {
        payload["expert_name"] = json!(exp_name);
    }
    if attribution.kind != nola_types::ReplyAttributionKind::Nola {
        payload["reply_attribution"] = json!(attribution);
    }
}

/// The external agent that a chat works with, and the model chosen for it. A chat without one belongs to Nola.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChatAgent { pub id: String, pub model: Option<String> }

impl ChatAgent {
    pub(crate) fn named(id: &str, model: Option<&str>) -> Option<Self> {
        let id = nola_types::canonical_execution_backend_id(id).filter(|id| crate::execution_backends::is_external_backend(Some(id)))?;
        Some(Self { id: id.to_owned(), model: model.map(str::trim).filter(|m| !m.is_empty()).map(str::to_owned) })
    }

    /// What the chat itself says counts, and otherwise its Bot.
    pub(crate) fn of(store: &Store, conv_id: &str) -> Option<Self> {
        let meta = store.get_kv(&crate::web_api::session_meta_key(conv_id)).ok().flatten().unwrap_or_default();
        let bot = crate::bot_conversation::conversation_bot_record(store, conv_id);
        let explicit = meta.bool_any(&["executionBackendExplicit", "execution_backend_explicit"]).unwrap_or(false);
        let own = meta.str_non_empty(&["executionBackend", "execution_backend"]).filter(|_| explicit || bot.is_none());
        let of_bot = bot.as_ref().and_then(|bot| Self::named(bot.execution_backend.as_deref()?, bot.model_override.as_deref()));
        let Some(own) = own else { return of_bot };
        let model = meta.str_non_empty(&["executionModel", "execution_model"]).map(str::to_owned);
        let mut agent = Self::named(own, model.as_deref())?;
        if agent.model.is_none() { agent.model = of_bot.filter(|bot| bot.id == agent.id).and_then(|bot| bot.model); }
        Some(agent)
    }

    /// Notes a choice for the next turns, on this device and on the others.
    pub(crate) fn choose(store: &Store, conv_id: &str, agent: Option<&Self>) {
        if Self::of(store, conv_id).as_ref() == agent { return; }
        let key = crate::web_api::session_meta_key(conv_id);
        let mut meta = store.get_kv(&key).ok().flatten().filter(Value::is_object).unwrap_or_else(|| json!({}));
        for old in ["execution_backend", "execution_backend_explicit", "execution_model", "executionModel"] { meta.as_object_mut().map(|m| m.remove(old)); }
        meta["executionBackend"] = json!(agent.map_or("nola", |agent| agent.id.as_str()));
        meta["executionBackendExplicit"] = json!(true);
        if let Some(model) = agent.and_then(|agent| agent.model.as_deref()) { meta["executionModel"] = json!(model); }
        let _ = store.set_kv(&key, &meta);
    }
}

/// Gives a turn from a terminal to an external agent and keeps the whole reply. The other hosts keep it themselves.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_agent_turn_in_terminal(
    store: &Store, conv_id: &str, agent: &ChatAgent, prompt: &str, asked: &str, workspace: &Path,
    run_cfg: AgentRunConfig, questions: Option<UserInputCallback>, expert: Option<(&str, &str)>,
    emit_turn_completed: bool, mut on_event: impl FnMut(AgentEvent),
) -> Result<AgentRunResult, AgentError> {
    let cancel = run_cfg.cancel;
    let effort = crate::runtime_state::normalize_reasoning_effort(run_cfg.route.reasoning_effort.as_deref());
    let permissions = crate::agent_permissions::AgentPermissions::new(
        Some((store, conv_id)), workspace, run_cfg.policy, run_cfg.approval, questions, &cancel,
    );
    let record = nola_engine::ConversationRuntime::new();
    record.begin_turn(conv_id, nola_types::new_id(), agent.id.clone(), Arc::clone(&cancel));
    let run = run_external_agent_as_engine_turn(
        store, conv_id, &agent.id, prompt, if run_cfg.auto_recall_memory { asked } else { "" }, workspace,
        agent.model.as_deref(), effort.as_deref(), &permissions, &cancel, emit_turn_completed,
        |event| { record.apply_event(conv_id, &event); on_event(event); },
    );
    let (model, reply, status) = match &run {
        Ok((res, model)) => (model.as_deref(), record.finish_turn_ok(conv_id, &res.final_text, res.usage.clone(), res.cancelled),
            nola_engine::runtime::turn_completion_status(res.cancelled, res.stop_reason.as_deref(), &res.final_text, false)),
        Err(error) => (None, record.finish_turn_error(conv_id, error.to_string()), "failed"),
    };
    if let Some(reply) = reply.filter(|r| !r.text.trim().is_empty() || !r.reasoning.trim().is_empty() || !r.tool_calls.is_empty()) {
        let tools: Vec<Value> = reply.tool_calls.iter().map(nola_engine::ToolCallRecord::to_legacy_web_json).collect();
        let mut payload = json!({
            "run_id": reply.run_id, "content": reply.text, "reasoning": reply.reasoning, "toolCalls": tools,
            "status": status, "cancelled": reply.cancelled, "usage": reply.usage,
        });
        if let Some(progress) = reply.reply_progress.filter(|_| status == "completed") { payload["reply_progress"] = json!(progress); }
        let (expert_id, expert_name) = expert.unzip();
        apply_reply_attribution_fields(&mut payload, model.or(agent.model.as_deref()), false, Some(&agent.id), expert_id, expert_name);
        store.append_event(conv_id, "chat_assistant", payload, nola_store::DEFAULT_MAX_EVENTS_PER_SCOPE)?;
    }
    run.map(|(res, _)| res)
}

/// Classify raw external CLI failure text into an actionable `LlmError` so clients
/// receive typed `CanonicalError` codes and `RecoveryAction`s instead of generic wire errors.
pub(crate) fn classify_external_cli_error(msg: String) -> nola_llm::LlmError {
    // "unexpected status 503 Service Unavailable: detail, url: …" from Codex, "API Error: 529 detail" from Claude Code.
    let answered = msg.strip_prefix("unexpected status ").or_else(|| msg.strip_prefix("API Error: ")).and_then(|rest| {
        let status = rest.get(..3)?.parse().ok().filter(|code| (400..600).contains(code))?;
        let detail = rest[3..].split_once(": ").map_or(&rest[3..], |(_, detail)| detail);
        Some((status, detail.split(", url: ").next().unwrap_or(detail).trim().to_owned()))
    });
    if let Some((status, detail)) = answered {
        let body = if detail.starts_with('{') { detail } else { json!({ "error": { "message": detail } }).to_string() };
        return nola_llm::LlmError::Status { status, body };
    }
    let lower = msg.to_ascii_lowercase();
    if lower.contains("context length")
        || lower.contains("context window")
        || lower.contains("maximum context")
        || lower.contains("prompt is too long")
        || lower.contains("too many tokens")
        || lower.contains("context_length_exceeded")
    {
        return nola_llm::LlmError::Status { status: 400, body: msg };
    }
    if lower.contains("rate limit")
        || lower.contains("429")
        || lower.contains("quota exceeded")
        || lower.contains("individual quota")
        || lower.contains("resource_exhausted")
        || lower.contains("usage limit")
        || lower.contains("too many requests")
    {
        return nola_llm::LlmError::Status { status: 429, body: msg };
    }
    if lower.contains("unauthorized")
        || lower.contains("not logged in")
        || lower.contains("login required")
        || lower.contains("please login")
        || lower.contains("sign in")
        || lower.contains("auth login")
        || lower.contains("run `claude login`")
        || lower.contains("authentication")
        || ["invalid api key", "incorrect api key", "api key not valid"].iter().any(|words| lower.contains(words))
        || lower.contains("token expired")
        || lower.contains("401")
    {
        return nola_llm::LlmError::Status { status: 401, body: msg };
    }
    if ["request timed out", "connection timed out", "connection refused", "connection reset", "connection lost", "econnreset", "network error"].iter().any(|words| lower.contains(words)) {
        return nola_llm::LlmError::Http(msg.strip_prefix("Network error: ").map(str::to_owned).unwrap_or(msg));
    }
    // Local CLI/shell errors (not installed, command/file not found) stay typed as Agent errors
    // rather than misleading HTTP 404 "Model or endpoint not found".
    if msg.trim_start().starts_with('{') { nola_llm::LlmError::Wire(msg) } else { nola_llm::LlmError::Agent(msg) }
}
