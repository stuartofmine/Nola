// SPDX-License-Identifier: Apache-2.0
//! Live SSE chat turn execution, paired-host turn streaming, hybrid device-tool bridging,
//! and cancellation-safe turn lifecycle guards.

use crate::json_args::JsonValueExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use nola_engine::{
    register_planning_tools, register_subagent_tools, AgentEngine, AgentEvent, AgentRunConfig,
    ApprovalCallback, ConversationRuntime, EffectivePolicy, ForceToolSet, HookRunner, ModelCaller,
    PlanningState, SubagentManager, UserInputCallback,
};
use nola_mcp::McpManager;
use nola_modules::a2ui::{
    list_conversation_surfaces, register_scoped_tools_with_turn as register_a2ui_tools,
};
use nola_modules::{effective_mcp_servers, ModulesSuite};
use nola_store::Store;
use nola_tools::{
    BrowserManager, PtyManager, SandboxMode, ShellExecutionPipeline, ToolContext, ToolHandler,
    ToolRegistry,
};
use nola_types::{
    new_id, now_ms, FrozenSystemBlock, HostCapabilities, MediaAttachment, PermissionProfile,
};
use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};

use crate::config::{build_frozen_system_blocks, load_active_config, resolve_model_route};
use crate::web_api::{build_agent_settings_snapshot, session_meta_key};

use super::attachments::decode_attachment_media;
use super::auth::{encode_sse_frame, respond_api_json};
use super::helpers::{
    apply_conversation_model_selection, collect_conversation_context_blocks,
    dispatch_selected_experts_parallel, extract_hybrid_device_tool_specs,
};
use super::interactions::{ChannelReader, DeviceToolProxy, PendingInteractions};
use super::paired::PairedTurnJournal;

pub(super) struct TurnSlotGuard {
    runtime: Arc<ConversationRuntime>,
    conv_id: String,
    cancel: Arc<AtomicBool>,
}

impl TurnSlotGuard {
    pub(super) fn new(
        runtime: Arc<ConversationRuntime>,
        conv_id: String,
        cancel: Arc<AtomicBool>,
    ) -> Self {
        Self {
            runtime,
            conv_id,
            cancel,
        }
    }
}

impl Drop for TurnSlotGuard {
    fn drop(&mut self) {
        self.runtime.release_turn_slot(&self.conv_id, &self.cancel);
    }
}

static IN_FLIGHT_MCP_DISCOVERY: std::sync::OnceLock<Mutex<std::collections::HashSet<String>>> =
    std::sync::OnceLock::new();

fn mcp_discovery_in_flight() -> &'static Mutex<std::collections::HashSet<String>> {
    IN_FLIGHT_MCP_DISCOVERY.get_or_init(|| Mutex::new(std::collections::HashSet::new()))
}

struct McpDiscoveryInFlightGuard {
    server_id: String,
}

impl Drop for McpDiscoveryInFlightGuard {
    fn drop(&mut self) {
        let mut in_flight = mcp_discovery_in_flight()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        in_flight.remove(&self.server_id);
    }
}

pub(super) fn discover_mcp_tools_with_runner<T, F>(
    server_id: &str,
    timeout: std::time::Duration,
    runner: F,
) -> Option<T>
where
    T: Send + 'static,
    F: FnOnce() -> Option<T> + Send + 'static,
{
    {
        let mut in_flight = mcp_discovery_in_flight()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !in_flight.insert(server_id.to_string()) {
            return None;
        }
    }
    let guard = McpDiscoveryInFlightGuard {
        server_id: server_id.to_string(),
    };
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _guard = guard;
        let _ = tx.send(runner());
    });
    rx.recv_timeout(timeout).ok().flatten()
}

#[allow(clippy::too_many_arguments)]
/// Discover MCP tools for one server without letting a slow/unreachable server stall the turn:
/// discovery runs on a deduplicated helper thread per server ID and is abandoned after `timeout`.
fn discover_mcp_tools_bounded(
    manager: &Arc<McpManager>,
    srv: &nola_types::McpServerConfig,
    timeout: std::time::Duration,
) -> Option<Vec<Arc<dyn ToolHandler>>> {
    let manager = Arc::clone(manager);
    let srv_owned = srv.clone();
    discover_mcp_tools_with_runner(&srv.id, timeout, move || {
        manager.discover_tools(&srv_owned).ok()
    })
}

fn session_accepts_turn_result(
    store: &Store,
    id: &str,
    sender: &mpsc::Sender<Vec<u8>>,
    crypto: Option<&str>,
) -> bool {
    match store.get_session(id) {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(error) => {
            let msg = error.to_string();
            let ce = nola_types::CanonicalError::from_code("storage_error", msg.clone());
            let frame = json!({
                "type": "error",
                "session_id": id,
                "code": "storage_error",
                "message": msg,
                "error_detail": ce
            });
            let _ = sender.send(encode_sse_frame(&frame, crypto));
            false
        }
    }
}

/// Identify an explicitly selected subscription profile before the generic
/// runtime can fall back to a different credential or billing method.
fn chatgpt_plan_selection(sess: Option<&nola_types::Session>, body: &Value) -> Option<(String, String)> {
    let intent = body.val_any(&["model_intent","modelIntent"]);
    let explicit = body.str_any(&["selectedModelSource","modelSource","model_source"]);
    let source = explicit.or_else(|| intent.and_then(|v| v.str_non_empty(&["source","connection_id","model_source"])))
        .or_else(|| sess.and_then(|s| s.model_connection.as_deref())).unwrap_or("");
    let model = body.str_non_empty(&["modelId","selectedModelId","model_id"])
        .or_else(|| intent.and_then(|v| v.as_str().or_else(|| v.str_non_empty(&["profile_id","model_id","modelId"]))))
        .or_else(|| {
            if explicit.is_some_and(str::is_empty) { None }
            else { sess.and_then(|s| s.model_id.as_deref()) }
        }).unwrap_or("");
    if super::chatgpt_plan::is_plan_reference(model) {
        let (profile_source, _) = model.split_once('/').unwrap_or((model, ""));
        return Some((profile_source.to_owned(), model.to_owned()));
    }
    if super::chatgpt_plan::is_plan_reference(source) {
        return Some((source.to_owned(), model.to_owned()));
    }
    // Conversation controls can store source and model by splitting the first colon.
    if source == "chatgpt-plan" {
        let full = format!("chatgpt-plan:{model}");
        let (profile_source, _) = full.split_once('/').unwrap_or((&full, ""));
        return Some((profile_source.to_owned(), full));
    }
    None
}

pub(super) fn handle_sse_chat_turn(
    req: Request,
    store: Store,
    suite: Arc<ModulesSuite>,
    pending: Arc<PendingInteractions>,
    browser_manager: Arc<BrowserManager>,
    mcp_manager: Arc<McpManager>,
    pty_manager: Arc<PtyManager>,
    shell_pipeline: Arc<ShellExecutionPipeline>,
    subagent_manager: Arc<Mutex<Option<Arc<SubagentManager>>>>,
    host_id: String,
    conversation_id: String,
    body: Value,
    crypto_tok: Option<String>,
    paired_mobile: bool,
    local_trust: bool,
) {
    // P1: Reject concurrent chat turns on the same conversation with HTTP 409 `conversation_busy`!
    let cancel = Arc::new(AtomicBool::new(false));
    if !pending
        .runtime
        .try_reserve_turn(&conversation_id, Arc::clone(&cancel))
    {
        let _ = respond_api_json(
            req,
            409,
            &json!({"error": "conversation_busy", "message": "a chat turn is already active for this conversation"}),
            crypto_tok.as_deref(),
        );
        return;
    }
    let cancel_guard = TurnSlotGuard::new(
        Arc::clone(&pending.runtime),
        conversation_id.clone(),
        Arc::clone(&cancel),
    );
    if body.get("expected_run_id").is_some() && body.get("submission_id").is_none() {
        drop(cancel_guard);
        let _ = respond_api_json(req,409,&json!({"error":"exact_run_resume_unavailable","message":"The host has no resumable worker for this request."}),crypto_tok.as_deref());
        return;
    }
    if let Err(err) = store.delete_kv(&format!("paired_worker:{conversation_id}")) {
        drop(cancel_guard);
        let _ = respond_api_json(req, 500, &json!({"error": err.to_string()}), crypto_tok.as_deref());
        return;
    }

    let mut raw_prompt = body.str_or(&["content", "prompt"], "")
        .to_string();
    if raw_prompt.trim().is_empty() {
        if let Some(msgs) = body.arr_any(&["messages"]) {
            if let Some(last_user) = msgs
                .iter()
                .rev()
                .find(|m| m.str_any(&["role"]) == Some("user"))
            {
                if let Some(s) = last_user.str_any(&["content"]) {
                    raw_prompt = s.to_string();
                } else if let Some(parts) = last_user.arr_any(&["content"]) {
                    let joined: Vec<&str> = parts
                        .iter()
                        .filter_map(|p| {
                            p.str_any(&["text", "content"])
                        })
                        .collect();
                    raw_prompt = joined.join("\n");
                }
            }
        }
    }
    if let Some(id) = body["queued_user_command_id"].as_str() {
        let text = body["client_id"].as_str().filter(|client| !client.is_empty()
            && body["submission_id"] == id && body["request_digest"].is_string())
            .ok_or_else(|| "queued action identity mismatch".to_owned())
            .and_then(|client| nola_modules::a2ui::queued_ui_action_text(
                &store, &super::paired_ui_queue_key(&conversation_id, client), id));
        match text {
            Ok(text) => raw_prompt = text,
            Err(error) => {
                let _ = respond_api_json(req, 409, &json!({"error":error}), crypto_tok.as_deref());
                return;
            }
        }
    }
    let attachments = body.arr_any(&["attachments"])
        .cloned()
        .unwrap_or_default();

    // Frozen mobile submissions may carry their images only in the last user message.
    let mut attachments = attachments;
    if let Some(parts) = body["messages"].as_array().and_then(|items| items.iter().rev().find(|m| m["role"]=="user"))
        .and_then(|message|message["content"].as_array()) {
        for part in parts {
            if let Some(url) = part.pointer("/image_url/url").and_then(Value::as_str).filter(|url|url.starts_with("data:image/")) {
                if !attachments.iter().any(|a|a["data_url"] == url || a["dataUrl"] == url) {
                    attachments.push(json!({"dataUrl":url}));
                }
            }
        }
    }
    // Compose effective prompt including text attachments, real media attachments, selected_experts, and ui_action!
    let mut prompt = raw_prompt.clone();
    let mut user_media: Vec<MediaAttachment> = Vec::new();
    for att in &attachments {
        let name = att.str_or(&["name"], "attachment");
        if let Some(media) = decode_attachment_media(att) {
            user_media.push(media);
        } else if let Some(text) = att.str_any(&["text"]) {
            prompt.push_str(&format!("\n\n[Attached file: {name}]\n{text}"));
        } else if let Some(mime) = att.str_any(&["mimeType"]) {
            prompt.push_str(&format!("\n\n[Attached media: {name} ({mime})]"));
        }
    }

    // Honor `selected_experts` / `selectedExperts` (accepting strings AND `{agent_id}`/`{id}`/`{expert_id}` objects!)
    let selected_expert_ids: Vec<String> = body.arr_any(&["selected_experts", "selectedExperts"])
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    v.as_str().or_else(|| {
                        v.str_any(&["agent_id", "agentId", "expert_id", "id"])
                    })
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();

    // Honor `ui_action` / `uiAction`
    if let Some(ui_act) = body
        .get("ui_action")
        .or_else(|| body.get("uiAction"))
        .filter(|v| !v.is_null())
    {
        if let Ok(act_json) = serde_json::to_string(ui_act) {
            prompt.push_str(&format!("\n\n[UI Action Context]\n{act_json}"));
        }
    }

    let mut cfg = load_active_config(&store);
    let (sess, conv_meta) = match store.get_session(&conversation_id).and_then(|session| {
        store.get_kv(&session_meta_key(&conversation_id)).map(|meta| (session, meta.unwrap_or_else(|| json!({}))))
    }) {
        Ok(settings) => settings,
        Err(error) => {
            let _ = respond_api_json(req, 500, &json!({"error":"storage_error","message":error.to_string()}), crypto_tok.as_deref());
            return;
        }
    };

    let settings = build_agent_settings_snapshot(&store, &suite);
    let body_perm_val = body.get("permissionProfile").or_else(|| body.get("permission_profile"));
    let explicit_body_profile = match body_perm_val
        .map(|v| PermissionProfile::parse_strict(v.as_str().unwrap_or("")))
        .transpose()
    {
        Ok(value) => value,
        Err(error) => {
            let _ = respond_api_json(req, 400, &json!({"error":"invalid_permission_profile","message":error}), crypto_tok.as_deref());
            return;
        }
    };
    let initial_profile = explicit_body_profile.unwrap_or_else(|| {
        settings
            .get("permission_profile")
            .and_then(|v| v.as_str())
            .and_then(|s| PermissionProfile::parse_strict(s).ok())
            .unwrap_or(PermissionProfile::WorkspaceAuto)
    });
    let _seeded_profile = if let Some(explicit) = explicit_body_profile {
        match crate::runtime_state::override_permission_profile_for_turn(&store, &conversation_id, explicit) {
            Ok(profile) => profile,
            Err(error) => {
                let _ = respond_api_json(req, 500, &json!({"error":"storage_error","message":error.to_string()}), crypto_tok.as_deref());
                return;
            }
        }
    } else {
        match crate::runtime_state::permission_profile_for_turn(&store, &conversation_id, initial_profile) {
            Ok(profile) => profile,
            Err(error) => {
                let _ = respond_api_json(req, 500, &json!({"error":"storage_error","message":error.to_string()}), crypto_tok.as_deref());
                return;
            }
        }
    };
    let turn_policy = crate::turn_context::resolve_turn_policy(
        &store,
        &cfg,
        Some(&conversation_id),
        None,
        explicit_body_profile,
    );
    let profile = turn_policy.effective_permission_profile;

    let turn_execution_backend = body
        .str_non_empty(&["execution_backend", "executionBackend", "backend_id", "backendId"])
        .or_else(|| conv_meta.str_non_empty(&["execution_backend", "executionBackend"]))
        .map(ToString::to_string);
    let turn_execution_model = body
        .str_non_empty(&["execution_model", "executionModel"])
        .map(ToString::to_string);
    let turn_external_session_id = body
        .str_non_empty(&["external_session_id", "externalSessionId"])
        .map(ToString::to_string);
    let is_external_turn =
        crate::execution_backends::is_external_backend(turn_execution_backend.as_deref());
    if is_external_turn {
        if let Err(err) = crate::turn_context::ensure_external_agent_allowed(&turn_policy) {
            drop(cancel_guard);
            let message = err
                .strip_prefix("external_agents_denied:")
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&err);
            let _ = respond_api_json(
                req,
                403,
                &json!({
                    "error": "external_agents_denied",
                    "code": "external_agents_denied",
                    "message": message
                }),
                crypto_tok.as_deref(),
            );
            return;
        }
    }

    let plan_selection = chatgpt_plan_selection(sess.as_ref(), &body);
    let using_plan = !is_external_turn && plan_selection.is_some();
    if !using_plan {
        if let Err(e) = apply_conversation_model_selection(&store, &mut cfg, sess.as_ref(), &body) {
            drop(cancel_guard);
            let _ = respond_api_json(
                req,
                400,
                &json!({"ok": false, "error": e}),
                crypto_tok.as_deref(),
            );
            return;
        }
    }
    let mut route = if is_external_turn {
        nola_types::ModelRouteConfig {
            connection_id: turn_execution_backend.clone().unwrap_or_else(|| "external".into()),
            endpoint: String::new(),
            protocol: nola_types::ModelProtocol::OpenAiChat,
            model: turn_execution_model.clone().unwrap_or_default(),
            api_key: String::new(),
            context_window: 128_000,
            compact_threshold_tokens: None,
            max_output_tokens: None,
            temperature: None,
            top_p: None,
            top_k: None,
            capabilities: nola_types::ModelCapabilities::default(),
            reasoning_effort: None,
            prompt_cache_key: None,
        }
    } else {
        let result = if let Some((source, selection)) = plan_selection {
            if local_trust {
                super::chatgpt_plan::route(&store, &source, &selection).map_err(str::to_owned)
            } else {
                Err("chatgpt_plan_local_only".to_owned())
            }
        } else {
            resolve_model_route(&cfg)
        };
        match result {
            Ok(r) => r,
            Err(e) => {
                drop(cancel_guard);
                let _ = respond_api_json(
                    req,
                    400,
                    &json!({"error": e, "code": "model_not_configured"}),
                    crypto_tok.as_deref(),
                );
                return;
            }
        }
    };
    let sse_route_model = route.model.clone();
    let effort_override = body.str_any(&["reasoningEffort", "reasoning_effort"])
        .or_else(|| conv_meta.str_any(&["reasoningEffort"]));
    if let Some(eff) = effort_override.filter(|s| !s.is_empty() && *s != "automatic") {
        route.reasoning_effort = Some(eff.to_string());
    }
    let turn_reasoning_effort = route.reasoning_effort.clone();

    // If a client attached raw PDF bytes (e.g. via dataUrl/data_base64) and the active model route
    // does not declare `native_pdf_input`, extract the PDF text and inject it into the prompt
    // instead of failing the turn with `model route does not declare native_pdf_input capability`.
    if !route.capabilities.native_pdf_input
        && user_media
            .iter()
            .any(|m| m.mime_type.eq_ignore_ascii_case("application/pdf"))
    {
        let mut retained_media = Vec::with_capacity(user_media.len());
        for media in user_media {
            if media.mime_type.eq_ignore_ascii_case("application/pdf") {
                if let Ok(raw_bytes) = super::base64_decode(&media.bytes_base64) {
                    if let Some(extracted) = nola_tools::extract_document_text_from_bytes(
                        &media.filename,
                        &media.mime_type,
                        &raw_bytes,
                    ) {
                        let clipped: String = extracted.chars().take(64_000).collect();
                        prompt.push_str(&format!(
                            "\n\n[Attached PDF: {}]\n{}",
                            media.filename, clipped
                        ));
                    } else {
                        prompt.push_str(&format!(
                            "\n\n[Attached PDF: {} (no selectable text extracted)]",
                            media.filename
                        ));
                    }
                }
            } else {
                retained_media.push(media);
            }
        }
        user_media = retained_media;
    }

    let fallback_routes = if using_plan { Vec::new() } else { crate::config::resolve_fallback_routes(&cfg) };
    let caller: Arc<dyn ModelCaller> = match crate::config::http_model_caller(300) {
        Ok(c) => Arc::new(c.with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route).with_fallbacks(fallback_routes.clone())),
        Err(e) => {
            drop(cancel_guard);
            let _ = respond_api_json(
                req,
                500,
                &json!({"error": e.user_friendly_message()}),
                crypto_tok.as_deref(),
            );
            return;
        }
    };

    // New composers send explicit mention chips to the main conversation agent.
    // Older clients retain their room SSE protocol.
    let main_agent_dispatch = body["expert_dispatch"].as_str() == Some("main_agent");
    let mut requested_experts = Vec::<Value>::new();
    if main_agent_dispatch {
        for target in &selected_expert_ids {
            match nola_engine::subagents::find_callable_expert(&store, target) {
                Ok(Some((expert, _))) => {
                    if !requested_experts.iter().any(|item| item["id"] == expert.id) {
                        requested_experts.push(json!({"id":expert.id,"name":expert.name}));
                    }
                }
                result => {
                    let detail = result.err().unwrap_or_else(|| format!("Unknown expert: {target}"));
                    let _ = respond_api_json(req, 409, &json!({"code":"expert_unavailable","error":detail}), crypto_tok.as_deref());
                    return;
                }
            }
        }
    }
    let admit_result =
        PairedTurnJournal::admit(&store, &host_id, &conversation_id, &body, &raw_prompt);
    let mut paired_turn = match admit_result {
        Ok(turn) => turn,
        Err(error) => {
            let _ = respond_api_json(req, 409, &json!({"error": error}), crypto_tok.as_deref());
            return;
        }
    };

    let user_event = json!({"content": &raw_prompt, "attachments": &attachments, "expertMentions": &requested_experts});
    let admitted = if let Some(replacement) = body.get("replacement") {
        let (Some(from), Some(latest)) = (replacement["fromSeq"].as_i64(), replacement["latestUserSeq"].as_i64()) else {
            let _ = respond_api_json(req, 400, &json!({"error":"invalid_edit_boundary"}), crypto_tok.as_deref());
            return;
        };
        store.replace_user_turn(&conversation_id, from, latest, user_event)
    } else {
        store.append_event(&conversation_id, "chat_user", user_event, 50_000).map(|_| true)
    };
    match admitted {
        Ok(true) => {}
        Ok(false) => {
            let _ = respond_api_json(req, 409, &json!({"error":"conversation_revision_conflict"}), crypto_tok.as_deref());
            return;
        }
        Err(error) => {
            let _ = respond_api_json(req, 500, &json!({"error":error.to_string()}), crypto_tok.as_deref());
            return;
        }
    }

    // Use per-conversation `sess.workspace_root` (when valid dir) instead of global `suite.workspace_root`!
    let effective_workspace_root = sess
        .as_ref()
        .map(|s| PathBuf::from(&s.workspace_root))
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| suite.workspace_root.clone());

    let network_allowed = turn_policy.network_allowed;
    let workspace_trusted = profile == PermissionProfile::AllowAll;
    let mut policy = EffectivePolicy::load(
        &effective_workspace_root,
        suite.user_home.as_deref(),
        workspace_trusted,
        Some(profile),
        network_allowed,
    );
    crate::web_api::apply_store_user_permission_rules(&store, &mut policy);
    crate::turn_context::apply_local_dev_tools_policy(
        &mut policy,
        turn_policy.enable_local_dev_tools,
    );
    crate::turn_context::apply_security_domain_policies(&mut policy, &turn_policy);
    let hooks = HookRunner::load(
        &effective_workspace_root,
        suite.user_home.as_deref(),
        workspace_trusted,
    );

    let auto_recall_memory = turn_policy.auto_recall_memory;

    // Resolve manual `@ExpertName` mentions in prompt when `selectedExperts` was not explicitly passed.
    let mut selected_expert_ids = selected_expert_ids;
    if !main_agent_dispatch && selected_expert_ids.is_empty() && prompt.contains('@') {
        let mentions = nola_modules::parse_expert_mentions(&prompt);
        if !mentions.is_empty() {
            let saved_experts = suite.list_records::<Value>("expert_peer").unwrap_or_default();
            for mention in mentions {
                let needle = mention.trim().to_ascii_lowercase();
                if needle.is_empty() {
                    continue;
                }
                if let Some(found) = saved_experts.iter().find(|e| {
                    let avail = e.str_or(&["availability"], "active");
                    if matches!(avail, "disabled" | "archived") {
                        return false;
                    }
                    let id_match = e.str_any(&["id"])
                        .map(|s| s.eq_ignore_ascii_case(&needle))
                        .unwrap_or(false);
                    let name_match = e.str_any(&["name"])
                        .map(|s| s.eq_ignore_ascii_case(&needle))
                        .unwrap_or(false);
                    id_match || name_match
                }) {
                    if let Some(eid) = found.str_any(&["id"]) {
                        if !selected_expert_ids.iter().any(|x| x == eid) {
                            selected_expert_ids.push(eid.to_string());
                        }
                    }
                }
            }
        }
    }

    // Real multi-agent `@expert` execution via `RoomRuntime::send_message_with_parallel` when `selectedExperts` is non-empty!
    if !main_agent_dispatch && !selected_expert_ids.is_empty() {
        let suite_for_room = Arc::clone(&suite);
        let room_ws = effective_workspace_root.clone();
        let conv_id_room = conversation_id.clone();
        let cancel_for_reader = Arc::clone(&cancel);
        let store_room = store.clone();
        let pending_room = Arc::clone(&pending);
        let crypto_for_room = crypto_tok;
        let requested_room_id = body.str_non_empty(&["roomId", "room_id"])
            .map(ToString::to_string);
        let (tx_room, rx_room) = mpsc::channel::<Vec<u8>>();
        if let Some(turn) = &paired_turn {
            let frame = json!({"type":"submission_receipt","receipt":turn.receipt});
            let _ = tx_room.send(encode_sse_frame(&frame,crypto_for_room.as_deref()));
        }
        std::thread::spawn(move || {
            let turn_guard = cancel_guard;
            let room_run_id = new_id();
            pending_room.runtime.begin_turn(
                &conv_id_room,
                room_run_id,
                route.model.clone(),
                Arc::clone(&cancel),
            );
            let room_res = dispatch_selected_experts_parallel(
                &suite_for_room,
                Arc::clone(&caller),
                route,
                policy,
                &room_ws,
                &conv_id_room,
                requested_room_id.as_deref(),
                &selected_expert_ids,
                &prompt,
                Arc::clone(&cancel),
            );
            let _commit_guard = crate::runtime_state::conversation_commit_guard();
            match room_res {
                Ok((room_id, replies)) => {
                    let mut combined_sections: Vec<String> = Vec::new();
                    for reply in &replies {
                        pending_room
                            .runtime
                            .record_expert_reply(&conv_id_room, reply.clone());
                        let expert_name = reply.str_or(&["expert_name", "name"], "Expert");
                        let content = reply.str_or(&["content"], "");
                        let expert_frame = json!({
                            "type": "expert_reply",
                            "session_id": conv_id_room,
                            "room_id": room_id,
                            "expert_id": reply.get("expert_id").cloned().unwrap_or(Value::Null),
                            "expert_name": expert_name,
                            "role": reply.get("role").cloned().unwrap_or(Value::Null),
                            "content": content,
                            "reply": reply
                        });
                        let _ = tx_room
                            .send(encode_sse_frame(&expert_frame, crypto_for_room.as_deref()));
                        if content.trim().is_empty() {
                            continue;
                        }
                        let section = if replies.len() > 1 {
                            format!("### @{expert_name}\n\n{content}")
                        } else {
                            content.to_string()
                        };
                        if !section.trim().is_empty() {
                            combined_sections.push(section);
                        }
                    }
                    let final_content = combined_sections.join("\n\n");
                    let was_cancelled = cancel.load(Ordering::Acquire);
                    let _ = pending_room.runtime.finish_turn_ok(
                        &conv_id_room,
                        &final_content,
                        nola_types::TokenUsage::default(),
                        was_cancelled,
                    );
                    let status = if was_cancelled {
                        "cancelled"
                    } else if final_content.is_empty() || replies.iter().any(|r| r["status"] != "completed") {
                        "incomplete"
                    } else {
                        "completed"
                    };
                    if !session_accepts_turn_result(&store_room, &conv_id_room, &tx_room, crypto_for_room.as_deref()) {
                        drop(turn_guard);
                        let _ = tx_room.send(b"data: [DONE]\n\n".to_vec());
                        return;
                    }
                    let _ = store_room.append_event(
                        &conv_id_room,
                        "chat_assistant",
                        json!({
                            "content": final_content,
                            "reasoning": "",
                            "toolCalls": [],
                            "uiSurfaces": [],
                            "status": status,
                            "roomId": room_id,
                            "expertReplies": replies
                        }),
                        50_000,
                    );
                    PairedTurnJournal::finish(paired_turn, &store_room, status, &final_content, "");
                    let completed_frame = json!({
                        "type": "turn_completed",
                        "session_id": conv_id_room,
                        "room_id": room_id,
                        "final_text": final_content,
                        "expert_replies": replies,
                        "status": status,
                        "cancelled": was_cancelled,
                        "stop_reason": if status == "incomplete" { Some("incomplete") } else { None }
                    });
                    let _ = tx_room.send(encode_sse_frame(
                        &completed_frame,
                        crypto_for_room.as_deref(),
                    ));
                }
                Err(e) => {
                    let _ = pending_room.runtime.finish_turn_error(&conv_id_room, e.clone());
                    if !session_accepts_turn_result(&store_room, &conv_id_room, &tx_room, crypto_for_room.as_deref()) {
                        drop(turn_guard);
                        let _ = tx_room.send(b"data: [DONE]\n\n".to_vec());
                        return;
                    }
                    PairedTurnJournal::finish(paired_turn, &store_room, "failed", "", "");
                    let ce = nola_types::CanonicalError::from_code("room_turn_failed", e.clone());
                    let err_frame = json!({
                        "type": "error",
                        "session_id": conv_id_room,
                        "message": e,
                        "error_detail": ce
                    });
                    let _ = tx_room.send(encode_sse_frame(&err_frame, crypto_for_room.as_deref()));
                }
            }
            drop(turn_guard);
            let _ = tx_room.send(b"data: [DONE]\n\n".to_vec());
        });
        let headers = vec![
            Header::from_bytes(
                &b"Content-Type"[..],
                &b"text/event-stream; charset=utf-8"[..],
            )
            .unwrap(),
            Header::from_bytes(&b"Cache-Control"[..], &b"no-cache"[..]).unwrap(),
            Header::from_bytes(&b"X-Accel-Buffering"[..], &b"no"[..]).unwrap(),
        ];
        let resp = Response::new(
            StatusCode(200),
            headers,
            ChannelReader::for_chat(rx_room, cancel_for_reader, paired_mobile),
            None,
            None,
        );
        let _ = req.respond(resp);
        return;
    }

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    if let Some(turn) = &paired_turn {
        let frame = json!({"type":"submission_receipt","receipt":turn.receipt});
        let _ = tx.send(encode_sse_frame(&frame, crypto_tok.as_deref()));
    }

    let runtime_run_id = paired_turn
        .as_ref()
        .and_then(|t| {
            t.receipt
                .pointer("/identity/submission_id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
        })
        .unwrap_or_else(new_id);

    // Live interactive approval callback with narrow session-scoped grant check `(conv_id, tool_name, target_key)`
    let tx_approval = tx.clone();
    let pending_approval = Arc::clone(&pending);
    let cancel_approval = Arc::clone(&cancel);
    let conv_id_for_approval = conversation_id.clone();
    let run_id_for_approval = runtime_run_id.clone();
    let crypto_for_approval = crypto_tok.clone();
    let approval_store = store.clone();
    let approval_workspace = effective_workspace_root.clone();
    // Pair FIFO admission with SSE publication; never hold this lock while waiting.
    let approval_admission = Mutex::new(());
    let approval_cb: ApprovalCallback = Arc::new(move |spec, args, reason| {
        let tool_name = spec.schema.name.clone();
        let live_workspace = approval_store
            .get_session(&conv_id_for_approval)
            .ok()
            .flatten()
            .map(|s| PathBuf::from(&s.workspace_root))
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| approval_workspace.clone());
        let target_key = nola_engine::approval_target_key_for_workspace(
            &tool_name,
            args,
            &live_workspace,
        );
        let active_profile = crate::web_api::effective_conversation_permission_profile(
            &approval_store,
            &conv_id_for_approval,
        );
        let approval_meta = nola_engine::classify_approval_metadata_for_profile(
            &tool_name,
            args,
            reason,
            active_profile,
        );
        let req_id = new_id();
        let mut review_args = args.clone();
        nola_llm::PrivacyRedactor::redact_json_value(&mut review_args);
        let resp_rx = {
            let _guard = approval_admission.lock().unwrap();
            if cancel_approval.load(Ordering::SeqCst) {
                return false;
            }
            if approval_meta.allow_session_grant
                && pending_approval.has_session_grant(&conv_id_for_approval, &tool_name, &target_key)
            {
                return true;
            }
            let resp_rx = pending_approval.register_approval_for_run_with_profile(
                req_id.clone(),
                conv_id_for_approval.clone(),
                Some(run_id_for_approval.clone()),
                tool_name.clone(),
                target_key.clone(),
                reason.to_string(),
                args.clone(),
                now_ms() + 120_000,
                active_profile,
            );
            // A parallel approval can land between lookup and registration.
            if approval_meta.allow_session_grant
                && pending_approval.has_session_grant(&conv_id_for_approval, &tool_name, &target_key)
            {
                pending_approval.remove_interaction(&conv_id_for_approval, &req_id);
                return !cancel_approval.load(Ordering::SeqCst);
            }
            let frame = json!({
                "type": "permission_requested",
                "request_id": req_id,
                "tool": tool_name,
                "reason": reason,
                "risk_level": approval_meta.risk_level,
                "allow_session_grant": approval_meta.allow_session_grant,
                "target_preview": approval_meta.target_preview,
                "suggested_prefix": approval_meta.suggested_prefix,
                "safe_review_text": format!("{tool_name} {review_args}"),
                "supports_intervention": false,
                "arguments": review_args
            });
            if tx_approval
                .send(encode_sse_frame(&frame, crypto_for_approval.as_deref()))
                .is_err()
            {
                pending_approval.remove_interaction(&conv_id_for_approval, &req_id);
                return false;
            }
            resp_rx
        };
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut timed_out_or_cancelled = false;
        let decision = loop {
            if cancel_approval.load(Ordering::SeqCst) {
                timed_out_or_cancelled = true;
                break false;
            }
            match resp_rx.recv_timeout(Duration::from_millis(100)) {
                Ok(allow) => break allow,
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
        pending_approval.remove_interaction(&conv_id_for_approval, &req_id);
        let resolved_frame = json!({
            "type": "permission_resolved",
            "request_id": req_id,
            "tool": tool_name,
            "allowed": decision,
            "reason": if timed_out_or_cancelled {
                if cancel_approval.load(Ordering::SeqCst) {
                    "cancelled"
                } else {
                    "timeout"
                }
            } else if decision {
                "approved"
            } else {
                "denied"
            }
        });
        let _ = tx_approval.send(encode_sse_frame(
            &resolved_frame,
            crypto_for_approval.as_deref(),
        ));
        if decision
            && approval_meta.allow_session_grant
            && pending_approval.has_session_grant(&conv_id_for_approval, &tool_name, &target_key)
        {
            let _ = nola_engine::policy::persist_session_target_approval(
                &approval_store,
                &conv_id_for_approval,
                &live_workspace,
                &tool_name,
                args,
            );
        }
        decision
    });

    // Live interactive user-input callback (`request_user_input`) -> emits SSE `user_question`
    let tx_question = tx.clone();
    let pending_question = Arc::clone(&pending);
    let cancel_question = Arc::clone(&cancel);
    let conv_id_for_question = conversation_id.clone();
    let run_id_for_question = runtime_run_id.clone();
    let crypto_for_question = crypto_tok.clone();
    let user_input_cb: UserInputCallback = Arc::new(move |question, options| {
        let req_id = new_id();
        let resp_rx = pending_question.register_question(
            req_id.clone(),
            conv_id_for_question.clone(),
            Some(run_id_for_question.clone()),
            question.to_string(),
            options.to_vec(),
        );
        let frame = json!({
            "type": "user_question",
            "request_id": req_id,
            "question": question,
            "options": options
        });
        let _ = tx_question.send(encode_sse_frame(&frame, crypto_for_question.as_deref()));
        let deadline = Instant::now() + Duration::from_secs(120);
        let mut timed_out_or_cancelled = false;
        let answer = loop {
            if cancel_question.load(Ordering::SeqCst) {
                timed_out_or_cancelled = true;
                break None;
            }
            match resp_rx.recv_timeout(Duration::from_millis(100)) {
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
        pending_question.remove_interaction(&conv_id_for_question, &req_id);
        let resolved_frame = json!({
            "type": "user_question_resolved",
            "request_id": req_id,
            "answered": answer.is_some(),
            "reason": if timed_out_or_cancelled {
                if cancel_question.load(Ordering::SeqCst) {
                    "cancelled"
                } else {
                    "timeout"
                }
            } else if answer.is_some() {
                "answered"
            } else {
                "dismissed"
            }
        });
        let _ = tx_question.send(encode_sse_frame(
            &resolved_frame,
            crypto_for_question.as_deref(),
        ));
        answer
    });

    let tool_locale = req.headers().iter()
        .find(|h| h.field.equiv("Accept-Language"))
        .map(|h| nola_modules::normalize_locale(Some(h.value.as_str())))
        .unwrap_or_else(|| crate::tui::tool_locale(None));
    let client_id_for_device_tools = body
        .get("client_id")
        .or_else(|| body.get("clientId"))
        .or_else(|| body.pointer("/device_bridge/client_id"))
        .or_else(|| body.pointer("/deviceBridge/clientId"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("nola-client")
        .to_string();
    let hybrid_device_tools = extract_hybrid_device_tool_specs(&body);

    let conv_id_c = conversation_id.clone();
    let cancel_for_reader = Arc::clone(&cancel);
    let store_persist = store.clone();
    let crypto_for_stream = crypto_tok.clone();
    // Drop the initial `caller` Arc before spawning so we can attach a per-stream retry notice
    // without holding any `tx` clone on the HTTP handler thread.
    drop(caller);
    std::thread::spawn(move || {
        let turn_guard = cancel_guard;
        let turn_assistant_msg_id = paired_turn
            .as_ref()
            .and_then(|t| {
                t.receipt
                    .pointer("/identity/assistant_message_id")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
            })
            .unwrap_or_else(|| runtime_run_id.clone());
        pending.runtime.begin_turn(
            &conv_id_c,
            runtime_run_id.clone(),
            route.model.clone(),
            Arc::clone(&cancel),
        );

        // Build per-turn caller with configured fallback routes + live SSE retry/429 notifications.
        let tx_retry = Mutex::new(tx.clone());
        let crypto_retry = crypto_for_stream.clone();
        let conv_id_retry = conv_id_c.clone();
        let caller: Arc<dyn ModelCaller> = match crate::config::http_model_caller(300) {
            Ok(c) => Arc::new(
                c.with_local_runtime_verifier(nola_modules::LocalModelProcessManager::verifies_local_route).with_fallbacks(fallback_routes)
                    .with_retry_notice(move |notice| {
                        let frame = json!({
                            "type": "status_notice",
                            "session_id": conv_id_retry,
                            "status": notice.status,
                            "delay_ms": notice.delay_ms,
                            "attempt": notice.attempt,
                            "max_retries": notice.max_retries,
                            "message": notice.display_message()
                        });
                        if let Ok(guard) = tx_retry.lock() {
                            let _ = guard.send(encode_sse_frame(&frame, crypto_retry.as_deref()));
                        }
                    }),
            ),
            Err(e) => {
                for j_frame in PairedTurnJournal::finish_and_frames(
                    paired_turn,
                    &store_persist,
                    "failed",
                    "",
                    "",
                ) {
                    let _ = tx.send(encode_sse_frame(&j_frame, crypto_for_stream.as_deref()));
                }
                let ce = nola_types::CanonicalError::from(&e);
                let msg = e.user_friendly_message();
                let _ = pending
                    .runtime
                    .finish_turn_error_canonical(&conv_id_c, ce.clone());
                let _ = store_persist.append_event(
                    &conv_id_c,
                    "turn_failed",
                    json!({
                        "type": "turn_failed",
                        "session_id": conv_id_c,
                        "code": ce.code,
                        "message": msg,
                        "error": msg,
                        "raw_error": e.to_string(),
                        "error_detail": ce,
                        "partial_text_len": 0
                    }),
                    50_000,
                );
                let err_frame = json!({
                    "type": "error",
                    "session_id": conv_id_c,
                    "code": ce.code,
                    "message": msg,
                    "error": msg,
                    "error_detail": ce
                });
                let _ = tx.send(encode_sse_frame(&err_frame, crypto_for_stream.as_deref()));
                drop(turn_guard);
                let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                return;
            }
        };

        // Run MCP discovery + tool registry assembly inside the worker thread so HTTP 200 SSE
        // headers flush immediately without stalling on slow/unreachable MCP servers.
        let mut registry = ToolRegistry::with_builtin_tools();
        suite.register_tools(&mut registry);
        let active_toolsets = crate::runtime_state::load_conversation_control_state(
            &store,
            &conv_id_c,
        )
        .active_toolset_ids;
        crate::orchestrator::tools::register_orchestration_tools(&mut registry, store.clone());
        let mut discovered_mcp_tools: Vec<Arc<dyn ToolHandler>> = Vec::new();
        for srv in effective_mcp_servers(&store, &suite.workspace_root).unwrap_or_default() {
            if cancel.load(Ordering::SeqCst) {
                break;
            }
            if srv.enabled {
                if let Some(tools) = discover_mcp_tools_bounded(
                    &mcp_manager,
                    &srv,
                    std::time::Duration::from_secs(3),
                ) {
                    for tool in tools {
                        discovered_mcp_tools.push(Arc::clone(&tool));
                        registry.register(tool);
                    }
                }
            }
        }
        // Override A2UI tools with conversation + store-epoch scoped authority and turn identity!
        let ui_authority_id = crate::web_api::ensure_source_store_epoch(&store);
        register_a2ui_tools(
            &suite,
            &mut registry,
            &ui_authority_id,
            &conversation_id,
            Some(&runtime_run_id),
            Some(&turn_assistant_msg_id),
        );
        // Register any client-declared hybrid device tools so model calls emit full SSE
        // `device_tool_request` and suspend until `POST /api/chat/conversations/{id}/device-tool`.
        for (spec, capability) in hybrid_device_tools {
            registry.register(Arc::new(DeviceToolProxy {
                spec,
                conversation_id: conversation_id.clone(),
                run_id: Some(runtime_run_id.clone()),
                host_id: host_id.clone(),
                client_id: client_id_for_device_tools.clone(),
                capability,
                tx: tx.clone(),
                pending: Arc::clone(&pending),
                cancel: Arc::clone(&cancel),
                crypto_tok: crypto_tok.clone(),
            }));
        }
        // Reuse server-lived `SubagentManager` so background subagents survive across turns and
        // can be inspected/stopped from subsequent turns or HTTP endpoints.
        let subagents = {
            let mut guard = subagent_manager.lock().unwrap();
            if let Some(existing) = guard.as_ref() {
                Arc::clone(existing)
            } else {
                let mgr = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
                let _ = mgr.reconcile_orphaned_tasks();
                *guard = Some(Arc::clone(&mgr));
                mgr
            }
        };
        let inbox = Arc::new(Mutex::new(Vec::<String>::new()));
        subagents.set_parent_inbox_for(&conversation_id, Arc::clone(&inbox));
        subagents.configure_parent_for(
            &conversation_id,
            nola_engine::ParentSessionConfig {
                route: route.clone(),
                policy: policy.clone(),
                hooks: hooks.clone(),
                parent_cancel: Some(Arc::clone(&cancel)),
                approval_callback: Some(Arc::clone(&approval_cb)),
                tool_factory: Some(crate::build_subagent_tool_factory(
                    &suite,
                    discovered_mcp_tools,
                    active_toolsets.clone(),
                )),
            },
        );
        subagents.set_source_delivery_check(Some(crate::check_source_delivery));
        register_subagent_tools(&subagents, &mut registry);
        drop(subagents);
        let planning = Arc::new(PlanningState::default());
        planning.set_user_input_callback(Some(user_input_cb));
        register_planning_tools(store.clone(), &planning, &mut registry);
        nola_modules::custom_tools::apply_active_toolsets(&store, &mut registry, &active_toolsets);
        drop(planning);

        let discloses_externally = caller.discloses_externally(&route);
        let engine = AgentEngine::new(store.clone(), Arc::new(registry), caller)
            .with_source_delivery_check(crate::check_source_delivery);
        let mut ctx = ToolContext::new(&effective_workspace_root);
        ctx.locale = tool_locale;
        // Reuse server-lived `ShellExecutionPipeline` and `PtyManager` so background shell jobs
        // and interactive PTYs (e.g. `claude`/`codex`/`opencode`) survive after the parent turn ends.
        ctx.shell = Arc::clone(&shell_pipeline);
        ctx.pty = Arc::clone(&pty_manager);
        ctx.permission_profile = policy.profile;
        ctx.sandbox_mode = SandboxMode::from_env();
        // Reuse the server-lived `BrowserManager` (sharing `NativeBrowserBridge`) so managed
        // Chromium sessions and tabs stay alive across turns.
        ctx.browser = Arc::clone(&browser_manager);

        let mut frozen_blocks = build_frozen_system_blocks(&effective_workspace_root, &cfg);
        frozen_blocks.extend(collect_conversation_context_blocks(
            &store,
            &suite,
            &conversation_id,
            &settings,
            discloses_externally,
        ));

        if !requested_experts.is_empty() {
            frozen_blocks.push(FrozenSystemBlock {
                id: "requested_experts".into(),
                text: format!("The user selected these experts for this turn (ID and display name): {}. Delegate the requested work to each via delegate_expert, then answer the user using their results.", json!(requested_experts)),
            });
        }

        let run_cfg = AgentRunConfig {
            session_id: Some(conversation_id.clone()),
            resume: true,
            route,
            frozen_system_blocks: frozen_blocks,
            host_capabilities: HostCapabilities {
                interactive_user_input: true,
                network_allowed,
            },
            policy,
            hooks,
            approval: Some(approval_cb),
            max_steps: 0,
            force_tool_set: ForceToolSet::Auto,
            stream: true,
            json_schema: None,
            cancel: Arc::clone(&cancel),
            auto_recall_memory,
            inbox: Some(inbox),
        };

        let mut ui_tool_args: std::collections::HashMap<String, Value> =
            std::collections::HashMap::new();
        let mut on_sse_event = |ev: AgentEvent| {
            pending.runtime.apply_event(&conv_id_c, &ev);
            if let Some(ref mut pt) = paired_turn {
                for j_frame in pt.on_agent_event(&store_persist, &ev) {
                    let _ = tx.send(encode_sse_frame(&j_frame, crypto_for_stream.as_deref()));
                }
            }
            if let AgentEvent::ToolStarted {
                call_id,
                name,
                arguments,
                ..
            } = &ev
            {
                if name == "render_ui_surface" || name == "delete_ui_surface" {
                    ui_tool_args.insert(call_id.clone(), arguments.clone());
                }
            }
            if let AgentEvent::ToolFinished {
                call_id,
                name,
                is_error,
                ..
            } = &ev
            {
                if !is_error && (name == "render_ui_surface" || name == "delete_ui_surface") {
                    let target_sid = ui_tool_args
                        .remove(call_id)
                        .as_ref()
                        .and_then(nola_modules::a2ui::extract_surface_id_from_args);
                    let surfaces = list_conversation_surfaces(&store_persist, &conv_id_c);
                    let matched: Vec<_> = if let Some(ref sid) = target_sid {
                        surfaces
                            .into_iter()
                            .filter(|s| s.identity.surface_id == *sid)
                            .collect()
                    } else {
                        surfaces
                            .into_iter()
                            .filter(|s| s.identity.owner.originating_run_id == runtime_run_id)
                            .collect()
                    };
                    for snap in matched {
                        if let Ok(val) = serde_json::to_value(&snap) {
                            pending.runtime.record_ui_surface(&conv_id_c, val.clone());
                            let ui_frame = json!({ "type": "ui_surface", "snapshot": val });
                            let _ = tx.send(encode_sse_frame(
                                &ui_frame,
                                crypto_for_stream.as_deref(),
                            ));
                        }
                    }
                }
            }
            if let Ok(ev_val) = serde_json::to_value(&ev) {
                let _ = tx.send(encode_sse_frame(&ev_val, crypto_for_stream.as_deref()));
            }
        };
        let mut external_reported_model = turn_execution_model.clone();
        let run_res = if is_external_turn {
            let ext_backend = turn_execution_backend.as_deref().unwrap_or("codex");
            let effective_ext_session_id = turn_external_session_id.clone().or_else(|| {
                crate::execution_backends::load_persisted_external_session_id(
                    &store_persist,
                    &conv_id_c,
                    ext_backend,
                )
            });
            match crate::execution_backends::run_external_agent_turn(
                ext_backend,
                &prompt,
                &effective_workspace_root,
                turn_execution_model.as_deref(),
                turn_reasoning_effort.as_deref(),
                effective_ext_session_id.as_deref(),
                &cancel,
                |ev| match ev {
                    crate::execution_backends::ExternalAgentStreamEvent::TextDelta(delta) => {
                        if !delta.is_empty() {
                            on_sse_event(AgentEvent::TextDelta { delta });
                        }
                    }
                    crate::execution_backends::ExternalAgentStreamEvent::ReasoningDelta(delta) => {
                        if !delta.is_empty() {
                            on_sse_event(AgentEvent::ReasoningDelta { delta });
                        }
                    }
                    crate::execution_backends::ExternalAgentStreamEvent::SessionStarted(sid) => {
                        crate::execution_backends::persist_external_session_id(
                            &store_persist,
                            &conv_id_c,
                            ext_backend,
                            &sid,
                        );
                        let frame = json!({
                            "type": "status",
                            "title": ext_backend,
                            "detail": "external_session_started",
                            "text": sid,
                            "session_id": conv_id_c
                        });
                        let _ = tx.send(encode_sse_frame(&frame, crypto_for_stream.as_deref()));
                    }
                    crate::execution_backends::ExternalAgentStreamEvent::ModelReported(m) => {
                        if external_reported_model.is_none() {
                            external_reported_model = Some(m);
                        }
                    }
                    crate::execution_backends::ExternalAgentStreamEvent::Usage(_)
                    | crate::execution_backends::ExternalAgentStreamEvent::FinalFallback(_)
                    | crate::execution_backends::ExternalAgentStreamEvent::Error(_) => {}
                },
            ) {
                Ok(er) => {
                    if let Some(m) = er.reported_model {
                        external_reported_model = Some(m);
                    }
                    if let Some(ref sid) = er.session_id {
                        crate::execution_backends::persist_external_session_id(
                            &store_persist,
                            &conv_id_c,
                            ext_backend,
                            sid,
                        );
                    }
                    crate::execution_backends::persist_external_turn_usage(
                        &store_persist,
                        &conv_id_c,
                        &er.usage,
                    );
                    on_sse_event(AgentEvent::TurnCompleted {
                        session_id: conv_id_c.clone(),
                        steps: 1,
                        usage: er.usage.clone(),
                        final_text: er.final_text.clone(),
                        stop_reason: None,
                        cancelled: er.cancelled,
                        status: er.cancelled.then(|| "cancelled".to_string()),
                    });
                    Ok(nola_engine::AgentRunResult {
                        session_id: conv_id_c.clone(),
                        final_text: er.final_text,
                        steps: 1,
                        usage: er.usage,
                        effects: Vec::new(),
                        cancelled: er.cancelled,
                        stop_reason: None,
                        verification: None,
                    })
                }
                Err(msg) => Err(nola_engine::AgentError::Llm(
                    nola_llm::LlmError::Wire(msg),
                )),
            }
        } else {
            engine.run_with_media(&ctx, &prompt, user_media, run_cfg, on_sse_event)
        };
        let effective_attribution_model: Option<&str> = if is_external_turn {
            external_reported_model.as_deref()
        } else {
            (!sse_route_model.is_empty()).then_some(sse_route_model.as_str())
        };
        let turn_reply_attribution = nola_types::ReplyAttribution::resolve(
            None,
            None,
            turn_execution_backend.as_deref(),
            effective_attribution_model,
        );
        let format_artifact_tools = |tools: &[nola_engine::ToolCallRecord]| -> Vec<Value> {
            tools.iter().map(|t| t.to_legacy_web_json()).collect()
        };
        let _commit_guard = crate::runtime_state::conversation_commit_guard();
        match run_res {
            Ok(res) => {
                let artifact = pending.runtime.finish_turn_ok(
                    &conv_id_c,
                    &res.final_text,
                    res.usage.clone(),
                    res.cancelled,
                );
                let final_content = artifact
                    .as_ref()
                    .map(|a| a.text.clone())
                    .filter(|t| !t.trim().is_empty())
                    .unwrap_or_else(|| res.final_text.clone());
                let reasoning = artifact
                    .as_ref()
                    .map(|a| a.reasoning.clone())
                    .unwrap_or_default();
                let tool_calls = artifact
                    .as_ref()
                    .map(|a| format_artifact_tools(&a.tool_calls))
                    .unwrap_or_default();
                let ui_surfaces = artifact
                    .as_ref()
                    .map(|a| a.ui_surfaces.clone())
                    .unwrap_or_default();
                let status = if res.cancelled {
                    "cancelled"
                } else if res.stop_reason.is_some()
                    || (final_content.is_empty() && ui_surfaces.is_empty())
                {
                    "incomplete"
                } else {
                    "completed"
                };
                if !session_accepts_turn_result(&store_persist, &conv_id_c, &tx, crypto_for_stream.as_deref()) {
                    drop(turn_guard);
                    let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                    return;
                }
                let terminal_frames = PairedTurnJournal::finish_and_frames(
                    paired_turn,
                    &store_persist,
                    status,
                    &final_content,
                    &reasoning,
                );
                let mut ok_payload = json!({
                    "content": final_content,
                    "reasoning": reasoning,
                    "toolCalls": tool_calls,
                    "status": status,
                    "stop_reason": res.stop_reason,
                    "cancelled": res.cancelled,
                    "uiSurfaces": ui_surfaces,
                    "usage": res.usage
                });
                if let Some(m) = effective_attribution_model {
                    ok_payload["model_id"] = json!(m);
                }
                if let Some(ref backend) = turn_execution_backend {
                    ok_payload["execution_backend"] = json!(backend);
                }
                if turn_reply_attribution.kind != nola_types::ReplyAttributionKind::Nola {
                    ok_payload["reply_attribution"] = json!(turn_reply_attribution);
                }
                let _ = store_persist.append_event(
                    &conv_id_c,
                    "chat_assistant",
                    ok_payload,
                    50_000,
                );
                for j_frame in terminal_frames {
                    let _ = tx.send(encode_sse_frame(&j_frame, crypto_for_stream.as_deref()));
                }
            }
            Err(e) => {
                let ce = nola_types::CanonicalError::from(&e);
                let friendly_msg = e.user_friendly_message();
                let artifact = pending
                    .runtime
                    .finish_turn_error_canonical(&conv_id_c, ce.clone());
                let partial_text = artifact
                    .as_ref()
                    .map(|a| a.text.clone())
                    .unwrap_or_default();
                let partial_reasoning = artifact
                    .as_ref()
                    .map(|a| a.reasoning.clone())
                    .unwrap_or_default();
                let partial_tools = artifact
                    .as_ref()
                    .map(|a| format_artifact_tools(&a.tool_calls))
                    .unwrap_or_default();
                let partial_surfaces = artifact
                    .as_ref()
                    .map(|a| a.ui_surfaces.clone())
                    .unwrap_or_default();
                if !session_accepts_turn_result(&store_persist, &conv_id_c, &tx, crypto_for_stream.as_deref()) {
                    drop(turn_guard);
                    let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                    return;
                }
                let terminal_frames = PairedTurnJournal::finish_and_frames(
                    paired_turn,
                    &store_persist,
                    "failed",
                    &partial_text,
                    &partial_reasoning,
                );
                if !partial_text.trim().is_empty()
                    || !partial_reasoning.trim().is_empty()
                    || !partial_tools.is_empty()
                {
                    let mut err_payload = json!({
                        "content": partial_text,
                        "reasoning": partial_reasoning,
                        "toolCalls": partial_tools,
                        "uiSurfaces": partial_surfaces,
                        "partial": true,
                        "status": "failed",
                        "error": friendly_msg
                    });
                    if let Some(m) = effective_attribution_model {
                        err_payload["model_id"] = json!(m);
                    }
                    if let Some(ref backend) = turn_execution_backend {
                        err_payload["execution_backend"] = json!(backend);
                    }
                    if turn_reply_attribution.kind != nola_types::ReplyAttributionKind::Nola {
                        err_payload["reply_attribution"] = json!(turn_reply_attribution);
                    }
                    let _ = store_persist.append_event(
                        &conv_id_c,
                        "chat_assistant",
                        err_payload,
                        50_000,
                    );
                }
                for j_frame in terminal_frames {
                    let _ = tx.send(encode_sse_frame(&j_frame, crypto_for_stream.as_deref()));
                }
                let _ = store_persist.append_event(
                    &conv_id_c,
                    "turn_failed",
                    json!({
                        "type": "turn_failed",
                        "session_id": conv_id_c,
                        "code": ce.code,
                        "message": friendly_msg,
                        "error": friendly_msg,
                        "raw_error": e.to_string(),
                        "error_detail": ce,
                        "partial_text_len": partial_text.len()
                    }),
                    50_000,
                );
                let err_frame = json!({
                    "type": "error",
                    "session_id": conv_id_c,
                    "code": ce.code,
                    "message": friendly_msg,
                    "error": friendly_msg,
                    "error_detail": ce
                });
                let _ = tx.send(encode_sse_frame(&err_frame, crypto_for_stream.as_deref()));
            }
        }
        drop(turn_guard);
        let _ = tx.send(b"data: [DONE]\n\n".to_vec());
    });

    let headers = vec![
        Header::from_bytes(
            &b"Content-Type"[..],
            &b"text/event-stream; charset=utf-8"[..],
        )
        .unwrap(),
        Header::from_bytes(&b"Cache-Control"[..], &b"no-cache"[..]).unwrap(),
        Header::from_bytes(&b"X-Accel-Buffering"[..], &b"no"[..]).unwrap(),
    ];
    let resp = Response::new(
        StatusCode(200),
        headers,
        ChannelReader::for_chat(rx, cancel_for_reader, paired_mobile),
        None,
        None,
    );
    let _ = req.respond(resp);
}

