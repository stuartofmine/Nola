// SPDX-License-Identifier: Apache-2.0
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
    AgentError, AgentEvent, AgentRunResult, ApprovalCallback, EffectivePolicy, InteractionHub,
    UserInputCallback,
};
use nola_store::Store;
use nola_types::{ModelCapabilities, ModelProtocol, ModelRouteConfig, PermissionProfile};
use serde_json::{json, Value};

use crate::config::AppliedConfig;
use crate::security_policy::{
    load_explicit_domain_policies, load_security_policy, SecurityPolicySnapshot, ToolDomainDecision,
};

/// Canonical per-turn resolved policy derived from `SecurityPolicySnapshot`,
/// `AppliedConfig`, and per-conversation `runtime_state`.
#[derive(Debug, Clone)]
pub struct ResolvedTurnPolicy {
    pub security_policy: SecurityPolicySnapshot,
    pub explicit_domains: BTreeSet<String>,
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
///   `security_policy.data_boundary.auto_recall_memory_default`.
/// - Resolves `effective_permission_profile` consistently with `runtime_state` and
///   `security_policy.tool_policy.default_permission_profile`.
pub fn resolve_turn_policy(
    store: &Store,
    cfg: &AppliedConfig,
    conv_id: Option<&str>,
    explicit_auto_recall: Option<bool>,
    explicit_permission_override: Option<PermissionProfile>,
) -> ResolvedTurnPolicy {
    let security_policy = load_security_policy(store, cfg);
    let explicit_domains = load_explicit_domain_policies(store);

    let cfg_allows_network = !cfg
        .network_policy
        .as_deref()
        .is_some_and(|p| p.trim().eq_ignore_ascii_case("deny"));
    let network_allowed = cfg_allows_network
        && security_policy.tool_policy.domain_policies.network != ToolDomainDecision::Deny;

    let external_agents_allowed =
        security_policy.tool_policy.domain_policies.external_agents != ToolDomainDecision::Deny;

    let enable_local_dev_tools = security_policy.tool_policy.enable_local_dev_tools;

    let auto_recall_memory =
        explicit_auto_recall.unwrap_or(security_policy.data_boundary.auto_recall_memory_default);

    let default_profile = PermissionProfile::parse_strict(
        &security_policy.tool_policy.default_permission_profile,
    )
    .unwrap_or(PermissionProfile::WorkspaceAuto);

    let effective_permission_profile = match (explicit_permission_override, conv_id) {
        (Some(explicit), Some(id)) => {
            crate::runtime_state::override_permission_profile_for_turn(store, id, explicit)
                .unwrap_or(explicit)
        }
        (Some(explicit), None) => explicit,
        (None, Some(id)) => {
            crate::runtime_state::permission_profile_for_turn(store, id, default_profile)
                .unwrap_or(default_profile)
        }
        (None, None) => default_profile,
    };

    ResolvedTurnPolicy {
        security_policy,
        explicit_domains,
        network_allowed,
        external_agents_allowed,
        enable_local_dev_tools,
        auto_recall_memory,
        effective_permission_profile,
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

pub use nola_modules::tool_policy::apply_local_dev_tools_policy;

pub fn apply_security_domain_policies(policy: &mut EffectivePolicy, turn: &ResolvedTurnPolicy) {
    turn.security_policy.tool_policy.domain_policies.apply(policy, &turn.explicit_domains);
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
            let tools = rec.arr_any(&["allowed_tools"]).map(Vec::as_slice).unwrap_or_default();
            let line = format!("- {entry} tools={}", serde_json::json!(tools));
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
    }
}

/// Load and hydrate `EffectivePolicy` with store permission rules, local dev tools, and security domains.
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
    apply_local_dev_tools_policy(&mut policy, turn_policy.enable_local_dev_tools);
    apply_security_domain_policies(&mut policy, turn_policy);
    policy
}

/// Execute an external agent backend turn (`codex`, `claude_code`, `antigravity`, `opencode`)
/// with canonical session-id persistence, usage recording, and `AgentEvent` forwarding.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_external_agent_as_engine_turn<F, S>(
    store: &Store,
    conv_id: &str,
    backend: &str,
    prompt: &str,
    workspace: &Path,
    model: Option<&str>,
    reasoning_effort: Option<&str>,
    external_session_id: Option<&str>,
    cancel: &Arc<AtomicBool>,
    emit_turn_completed: bool,
    mut on_event: F,
    mut on_session_started: S,
) -> Result<(AgentRunResult, Option<String>), AgentError>
where
    F: FnMut(AgentEvent),
    S: FnMut(&str),
{
    let effective_sid = external_session_id.map(ToString::to_string).or_else(|| {
        crate::execution_backends::load_persisted_external_session_id(store, conv_id, backend)
    });
    let mut reported_model = model.map(ToString::to_string);
    let res = crate::execution_backends::run_external_agent_turn(
        backend,
        prompt,
        workspace,
        model,
        reasoning_effort,
        effective_sid.as_deref(),
        cancel,
        |ev| match ev {
            crate::execution_backends::ExternalAgentStreamEvent::TextDelta(delta) => {
                if !delta.is_empty() {
                    on_event(AgentEvent::TextDelta { delta });
                }
            }
            crate::execution_backends::ExternalAgentStreamEvent::ReasoningDelta(delta) => {
                if !delta.is_empty() {
                    on_event(AgentEvent::ReasoningDelta { delta });
                }
            }
            crate::execution_backends::ExternalAgentStreamEvent::SessionStarted(sid) => {
                crate::execution_backends::persist_external_session_id(store, conv_id, backend, &sid);
                on_session_started(&sid);
            }
            crate::execution_backends::ExternalAgentStreamEvent::ModelReported(m) => {
                if reported_model.is_none() {
                    reported_model = Some(m);
                }
            }
            crate::execution_backends::ExternalAgentStreamEvent::Usage(_)
            | crate::execution_backends::ExternalAgentStreamEvent::FinalFallback(_)
            | crate::execution_backends::ExternalAgentStreamEvent::Error(_) => {}
        },
    )
    .map_err(|msg| AgentError::Llm(nola_llm::LlmError::Wire(msg)))?;

    if let Some(m) = res.reported_model {
        reported_model = Some(m);
    }
    if let Some(ref sid) = res.session_id {
        crate::execution_backends::persist_external_session_id(store, conv_id, backend, sid);
    }
    crate::execution_backends::persist_external_turn_usage(store, conv_id, &res.usage);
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
    refresh_session_workspace: bool,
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
        let live_ws = if refresh_session_workspace {
            resolve_session_workspace(&store, &conversation_id, &workspace)
        } else {
            workspace.clone()
        };
        let target_key =
            nola_engine::approval_target_key_for_workspace(tool_name, args, &live_ws);
        let active_profile =
            crate::web_api::effective_conversation_permission_profile(&store, &conversation_id);
        let meta =
            nola_engine::classify_approval_metadata_for_profile(tool_name, args, reason, active_profile);
        let req_id = format!("{request_prefix}{}", nola_types::new_id());
        let expires_at_ms = nola_types::now_ms() + timeout_ms;
        let mut review_args = args.clone();
        nola_llm::PrivacyRedactor::redact_json_value(&mut review_args);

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
            let rx = hub.register_approval_for_run_with_profile(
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
                reason,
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
        let decision = loop {
            if is_aborted() {
                timed_out_or_cancelled = true;
                break false;
            }
            match rx.recv_timeout(Duration::from_millis(60)) {
                Ok(allow) => break allow && !is_aborted(),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if Instant::now() >= deadline {
                        timed_out_or_cancelled = true;
                        break false;
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    timed_out_or_cancelled = true;
                    break false;
                }
            }
        };
        hub.remove_interaction(&conversation_id, &req_id);
        on_resolved(&req_id, tool_name, decision, timed_out_or_cancelled);
        if decision
            && meta.allow_session_grant
            && hub.has_session_grant(&conversation_id, tool_name, &target_key)
        {
            let _ = nola_engine::policy::persist_session_target_approval(
                &store,
                &conversation_id,
                &live_ws,
                tool_name,
                args,
            );
        }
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

/// Resolve a conversation's live workspace directory from `Store`, falling back to `fallback`.
pub(crate) fn resolve_session_workspace(store: &Store, conv_id: &str, fallback: &Path) -> PathBuf {
    store
        .get_session(conv_id)
        .ok()
        .flatten()
        .map(|s| PathBuf::from(&s.workspace_root))
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| fallback.to_path_buf())
}

/// Persist durable always-allow and/or session-target approval grants for an approved tool call.
#[allow(clippy::too_many_arguments)]
pub(crate) fn persist_approval_grants(
    store: &Store,
    conv_id: &str,
    fallback_ws: &Path,
    tool_name: &str,
    args: &Value,
    reason: &str,
    persist_always: bool,
    persist_session: bool,
) {
    let ws = resolve_session_workspace(store, conv_id, fallback_ws);
    if persist_always {
        let active_profile = crate::web_api::effective_conversation_permission_profile(store, conv_id);
        crate::web_api::persist_always_allow_rule_with_context(
            store,
            &ws,
            tool_name,
            args,
            reason,
            active_profile,
        );
    }
    if persist_session {
        let _ = nola_engine::policy::persist_session_target_approval(store, conv_id, &ws, tool_name, args);
    }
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

/// Resolve A2UI surface snapshots updated by a `render_ui_surface` or `delete_ui_surface` call.
pub(crate) fn resolve_updated_a2ui_surfaces(
    store: &Store,
    conv_id: &str,
    run_id: &str,
    tool_args: Option<&Value>,
) -> Vec<nola_modules::a2ui::UiSnapshot> {
    let target_sid = tool_args.and_then(nola_modules::a2ui::extract_surface_id_from_args);
    let surfaces = nola_modules::a2ui::list_conversation_surfaces(store, conv_id);
    if let Some(ref sid) = target_sid {
        surfaces
            .into_iter()
            .filter(|s| s.identity.surface_id == *sid)
            .collect()
    } else {
        surfaces
            .into_iter()
            .filter(|s| s.identity.owner.originating_run_id == run_id)
            .collect()
    }
}
