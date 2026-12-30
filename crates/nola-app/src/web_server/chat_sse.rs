// SPDX-License-Identifier: AGPL-3.0-only
//! Live SSE chat turn execution, paired-host turn streaming, hybrid device-tool bridging,
//! and cancellation-safe turn lifecycle guards.

use crate::json_args::JsonValueExt;
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use nola_engine::{
    register_planning_tools, register_subagent_tools, AgentEvent, AgentRunConfig,
    ApprovalCallback, ConversationRuntime, ForceToolSet, ModelCaller, PlanningState,
    SubagentManager, UserInputCallback,
};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_tools::{SandboxMode, ToolContext};
use nola_types::{new_id, HostCapabilities, PermissionProfile};
use serde_json::{json, Value};
use tiny_http::{Header, Request, Response, StatusCode};

use crate::config::{build_frozen_system_blocks, load_active_config, resolve_model_route};
use crate::turn_attachments::TurnAttachments;
use crate::web_api::session_meta_key;

use super::auth::{canonical_error, encode_sse_frame, encode_sse_serializable, respond_api_json};
use super::helpers::{
    apply_conversation_model_selection, collect_conversation_context_blocks,
    dispatch_selected_experts_parallel, extract_hybrid_device_tool_specs,
};
use super::interactions::{ChannelReader, DeviceToolProxy};
use super::paired::PairedTurnJournal;
use super::WebServerState;

pub(super) struct TurnSlotGuard {
    runtime: Arc<ConversationRuntime>,
    conv_id: String,
    cancel: Arc<AtomicBool>,
    permit: Option<crate::continuity::TurnPermit>,
}

impl TurnSlotGuard {
    pub(super) fn new(runtime: Arc<ConversationRuntime>, conv_id: String, cancel: Arc<AtomicBool>) -> Self {
        Self { runtime, conv_id, cancel, permit: None }
    }
}

impl Drop for TurnSlotGuard {
    fn drop(&mut self) {
        self.permit.take();
        self.runtime.release_turn_slot(&self.conv_id, &self.cancel);
    }
}

fn respond_sse_stream(req: Request, turn: StartedTurn) {
    let StartedTurn { frames, cancel, resumable, run_id } = turn;
    let mut headers = vec![
        Header::from_bytes(&b"Content-Type"[..], &b"text/event-stream; charset=utf-8"[..]).unwrap(),
        Header::from_bytes(&b"Cache-Control"[..], &b"no-cache"[..]).unwrap(),
        Header::from_bytes(&b"X-Accel-Buffering"[..], &b"no"[..]).unwrap(),
    ];
    // Acknowledge ownership only for accepted turns. Older clients still
    // cancel on disconnect; clients can probe this header before detaching.
    if resumable {
        headers.push(Header::from_bytes(&b"X-Nola-Resumable"[..], &b"1"[..]).unwrap());
    }
    if let Some(header) = run_id.and_then(|id| Header::from_bytes(&b"X-Nola-Run-Id"[..], id.as_bytes()).ok()) {
        headers.push(header);
    }
    let resp = Response::new(
        StatusCode(200),
        headers,
        ChannelReader::for_chat(frames, cancel, resumable),
        None,
        None,
    );
    let _ = req.respond(resp);
}

fn send_sse(tx: &mpsc::Sender<Vec<u8>>, frame: &Value, crypto: Option<&str>) {
    let _ = tx.send(encode_sse_frame(frame, crypto));
}

fn attach_turn_metadata(
    payload: &mut Value,
    model_id: Option<&str>,
    execution_backend: Option<&str>,
    attribution: &nola_types::ReplyAttribution,
    image_attachments: &[Value],
) {
    if let Some(m) = model_id { payload["model_id"] = json!(m); }
    if let Some(b) = execution_backend { payload["execution_backend"] = json!(b); }
    if attribution.kind != nola_types::ReplyAttributionKind::Nola {
        payload["reply_attribution"] = json!(attribution);
    }
    if !image_attachments.is_empty() { payload["attachments"] = json!(image_attachments); }
}

/// A terminal success tells both the observer and the composer it is safe to
/// reload history and send the next item. Do not publish it for a failed write.
fn commit_assistant_turn(
    store: &Store, id: &str, payload: Value, paired: Option<PairedTurnJournal>,
    status: &str, text: &str, reasoning: &str, sender: &mpsc::Sender<Vec<u8>>, crypto: Option<&str>,
) -> bool {
    let commit = store.append_event(id, "chat_assistant", payload, 50_000);
    let seal_status = if commit.is_err() { "failed" } else { status };
    let mut sealed = true;
    for frame in PairedTurnJournal::finish_and_frames(paired, store, seal_status, text, reasoning) {
        if frame["type"] == "error" { sealed = false; }
        send_sse(sender, &frame, crypto);
    }
    if let Err(error) = commit {
        if sealed {
            let detail = nola_types::CanonicalError::from(&error);
            send_sse(sender, &json!({
                "type": "error", "session_id": id, "code": "storage_error",
                "message": detail.user_message, "error_detail": detail
            }), crypto);
        }
        return false;
    }
    sealed
}

fn session_accepts_turn_result(
    store: &Store, id: &str, sender: &mpsc::Sender<Vec<u8>>, crypto: Option<&str>,
) -> bool {
    match store.get_session(id) {
        Ok(Some(_)) => true,
        Ok(None) => false,
        Err(error) => {
            let msg = error.to_string();
            let ce = nola_types::CanonicalError::from_code("storage_error", msg.clone());
            send_sse(sender, &json!({
                "type": "error", "session_id": id, "code": "storage_error",
                "message": msg, "error_detail": ce
            }), crypto);
            false
        }
    }
}

/// Identify an explicitly selected or inherited default ChatGPT subscription profile before generic fallback.
fn chatgpt_plan_selection(
    store: &Store,
    cfg: &crate::config::AppliedConfig,
    sess: Option<&nola_types::Session>,
    body: &Value,
) -> Option<(String, String)> {
    let (raw_source, raw_model) = crate::model_control::routing::conversation_selection(sess, body);
    if raw_source.is_none() && raw_model.is_none() {
        let pid = super::chatgpt_plan::active_default_plan_profile_id(store, cfg)?;
        let (profile_source, _) = pid.split_once('/').unwrap_or((pid.as_str(), ""));
        return Some((profile_source.to_owned(), pid));
    }
    let (source, model) = (raw_source.unwrap_or_default(), raw_model.unwrap_or_default());
    if super::chatgpt_plan::is_plan_reference(model) {
        let (profile_source, _) = model.split_once('/').unwrap_or((model, ""));
        return Some((profile_source.to_owned(), model.to_owned()));
    }
    if super::chatgpt_plan::is_plan_reference(source) {
        return Some((source.to_owned(), model.to_owned()));
    }
    if source == "chatgpt-plan" {
        let full = format!("chatgpt-plan:{model}");
        let (profile_source, _) = full.split_once('/').unwrap_or((&full, ""));
        return Some((profile_source.to_owned(), full));
    }
    None
}

const MAX_STAGED_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

fn sanitize_staged_attachment_name(raw: &str, idx: usize) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let cleaned: String = base.chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '_' })
        .collect();
    let trimmed = cleaned.trim_start_matches('.').trim_matches('_');
    if trimmed.is_empty() {
        format!("attachment_{idx}.bin")
    } else {
        trimmed[..trimmed.len().min(120)].to_owned()
    }
}

/// Strips client-supplied `path` fields, and puts a file that the model cannot be given and that has
/// no text into `.nola-staged-attachments`, where its tools can work with it.
pub(crate) fn stage_binary_attachments_for_turn(
    workspace_root: &Path, attachments: &[Value], stage_media_for_external: bool, takes: &dyn Fn(&str) -> bool,
) -> (Vec<Value>, Vec<Value>) {
    let mut prepared = Vec::with_capacity(attachments.len());
    let mut persisted = Vec::with_capacity(attachments.len());
    let mut stage_dir: Option<PathBuf> = None;

    for (idx, att) in attachments.iter().enumerate() {
        let mut sanitized_att = att.clone();
        if let Some(obj) = sanitized_att.as_object_mut() { obj.remove("path"); }
        let fallback = format!("attachment_{idx}");
        let name = sanitized_att.str_non_empty(&["name", "filename"]).unwrap_or(&fallback).to_owned();
        let data_url_raw = sanitized_att.str_non_empty(&["data_url", "dataUrl"]);
        let has_data_url = data_url_raw.is_some();
        let has_text = sanitized_att.str_any(&["extracted_text", "extractedText", "text"])
            .is_some_and(|s| !s.trim().is_empty());
        let b64_from_data_url = if stage_media_for_external {
            data_url_raw.and_then(|du| du.split_once("base64,").map(|(_, b)| b))
        } else {
            None
        };
        let b64_raw = sanitized_att.str_non_empty(&[
            "data_base64", "base64_data", "base64Data", "dataBase64", "bytes_base64", "base64", "data",
        ]).or(b64_from_data_url);

        let should_stage = if stage_media_for_external {
            !has_text && b64_raw.is_some()
        } else {
            !has_data_url && !has_text && b64_raw.is_some()
        };
        let staged_entry = should_stage.then_some(b64_raw).flatten().and_then(|b64| {
            let encoded: String = b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
            let bytes = (!encoded.is_empty()).then(|| BASE64_STANDARD.decode(&encoded).ok()).flatten()?;
            if bytes.is_empty() || bytes.len() > MAX_STAGED_ATTACHMENT_BYTES { return None; }
            let explicit_mime = sanitized_att.str_non_empty(&["mime_type", "mimeType", "media_type", "mediaType"]).unwrap_or("");
            let resolved_mime = nola_tools::binary_docs::attachment_mime(&name, explicit_mime, &bytes);
            let mime_lower = resolved_mime.to_ascii_lowercase();
            if !stage_media_for_external && (mime_lower == "application/pdf" || takes(&mime_lower) || nola_tools::extract_document_text_from_bytes(&name, &mime_lower, &bytes).is_some()) {
                return None;
            }
            let dir = match &stage_dir {
                Some(d) => d.clone(),
                None => {
                    let cand = workspace_root.join(".nola-staged-attachments").join(new_id());
                    std::fs::create_dir_all(&cand).ok()?;
                    stage_dir = Some(cand.clone());
                    cand
                }
            };
            let safe_name = sanitize_staged_attachment_name(&name, idx);
            let mut dest = dir.join(&safe_name);
            if dest.exists() { dest = dir.join(format!("{idx}_{safe_name}")); }
            std::fs::write(&dest, &bytes).ok()?;
            Some(json!({"name": name, "mimeType": resolved_mime, "path": dest.to_string_lossy()}))
        });

        let prepared_entry = staged_entry.clone().unwrap_or_else(|| sanitized_att.clone());
        let persisted_entry = if stage_media_for_external && has_data_url {
            sanitized_att
        } else {
            staged_entry.unwrap_or_else(|| {
                let mut clean = sanitized_att;
                if should_stage {
                    if let Some(obj) = clean.as_object_mut() {
                        for k in ["data_base64", "base64_data", "base64Data", "dataBase64", "bytes_base64", "base64", "data"] {
                            obj.remove(k);
                        }
                    }
                }
                clean
            })
        };
        prepared.push(prepared_entry);
        persisted.push(persisted_entry);
    }
    (prepared, persisted)
}

/// Who asks for a turn, and what that allows.
pub(super) struct TurnCaller {
    pub(super) crypto_tok: Option<String>,
    pub(super) paired_mobile: bool,
    pub(super) local_trust: bool,
    pub(super) locale: crate::tui::i18n::TuiLocale,
}

/// A turn that the host accepted and runs on a thread of its own.
pub(super) struct StartedTurn {
    frames: mpsc::Receiver<Vec<u8>>,
    cancel: Arc<AtomicBool>,
    resumable: bool,
    /// Only a locally generated ID. A signed paired submission already
    /// carries its identity inside the protected journal receipt.
    run_id: Option<String>,
}

pub(super) fn handle_sse_chat_turn(
    req: Request, state: &WebServerState, conversation_id: &str, body: Value, caller: TurnCaller,
) {
    let crypto_tok = caller.crypto_tok.clone();
    match start_chat_turn(state, conversation_id, body, caller) {
        Ok(turn) => respond_sse_stream(req, turn),
        Err((status, refusal)) => { let _ = respond_api_json(req, status, &refusal, crypto_tok.as_deref()); }
    }
}

/// The one way into a turn of this host, for a client and for the queue. A
/// refusal tells the reason in the language of the caller.
pub(super) fn start_chat_turn(
    state: &WebServerState, conversation_id: &str, body: Value, caller: TurnCaller,
) -> Result<StartedTurn, (u16, Value)> {
    let locale = caller.locale;
    prepare_chat_turn(state, conversation_id, body, caller).map_err(|(status, mut refusal)| {
        if let Some(error) = refusal.as_object().map(|map| canonical_error(status, map)) {
            refusal["error_detail"] = json!(crate::reasons::told(error, locale));
        }
        (status, refusal)
    })
}

fn prepare_chat_turn(
    state: &WebServerState, conversation_id: &str, body: Value, caller: TurnCaller,
) -> Result<StartedTurn, (u16, Value)> {
    let TurnCaller { crypto_tok, paired_mobile, local_trust, locale } = caller;
    let WebServerState { store, suite, conversation_runtime: runtime, browser_manager, mcp_manager, pty_manager,
        shell_pipeline, subagent_manager, host_id, .. } = state;
    let (store, runtime, host_id) = (store.clone(), Arc::clone(runtime), host_id.clone());
    let (suite, browser_manager, mcp_manager) = (Arc::clone(suite), Arc::clone(browser_manager), Arc::clone(mcp_manager));
    let (pty_manager, shell_pipeline, subagent_manager) = (Arc::clone(pty_manager), Arc::clone(shell_pipeline), Arc::clone(subagent_manager));
    let conversation_id = crate::runtime_state::resolve_canonical_session_id(&store, conversation_id);
    let cancel = Arc::new(AtomicBool::new(false));
    if !runtime.try_reserve_turn_wait_if_cancelling(&conversation_id, Arc::clone(&cancel), Duration::from_secs(3)) {
        return Err((409, json!({
            "error": "conversation_busy", "message": "a chat turn is already active for this conversation"
        })));
    }
    // Every refusal below gives the slot back before the client hears of it.
    let mut cancel_guard = TurnSlotGuard::new(Arc::clone(&runtime), conversation_id.clone(), Arc::clone(&cancel));
    // Ownership can change while waiting for cancellation of a preceding turn.
    match crate::continuity::TurnPermit::reserve(&store, &conversation_id) {
        Ok(permit) => cancel_guard.permit = Some(permit),
        Err((code, _)) => return Err((super::code_http_status(code), json!({"error":code}))),
    }
    if body.get("expected_run_id").is_some() && body.get("submission_id").is_none() {
        return Err((409, json!({
            "error": "exact_run_resume_unavailable", "message": "The host has no resumable worker for this request."
        })));
    }
    if let Err(err) = store.delete_kv(&format!("paired_worker:{conversation_id}")) {
        return Err((500, json!({"error": err.to_string()})));
    }

    // This affects only the lifetime of the SSE reader. It grants no mobile
    // privileges and never changes the toolset or explicit stop semantics.
    let resumable = paired_mobile || body["keep_running_on_disconnect"] == true;
    let mut raw_prompt = crate::turn_context::chat_request_text(&body);
    if let Some(id) = body["queued_user_command_id"].as_str() {
        let text = body["client_id"].as_str()
            .filter(|c| !c.is_empty() && body["submission_id"] == id && body["request_digest"].is_string())
            .ok_or_else(|| "queued action identity mismatch".to_owned())
            .and_then(|c| nola_modules::a2ui::queued_ui_action_text(&store, &super::paired_ui_queue_key(&conversation_id, c), id));
        match text {
            Ok(t) => raw_prompt = t,
            Err(error) => return Err((409, json!({"error": error}))),
        }
    }

    let mut attachments = body.arr_any(&["attachments"]).cloned().unwrap_or_default();
    if let Some(parts) = body["messages"].as_array()
        .and_then(|items| items.iter().rev().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_array())
    {
        for part in parts {
            if let Some(url) = part.pointer("/image_url/url").and_then(Value::as_str).filter(|u| u.starts_with("data:image/")) {
                if !attachments.iter().any(|a| a["data_url"] == url || a["dataUrl"] == url) {
                    attachments.push(json!({"dataUrl": url}));
                }
            }
        }
    }
    // Validate in the runtime that owns this turn. Never stage data or
    // publish even a provisional receipt for a stale or redirected queue item.
    let queued = if let Some(id) = body.get("queued_message_id").filter(|v| !v.is_null()) {
        let valid = body.get("replacement").is_none() && body["queued_user_command_id"].is_null()
            && body["ui_action"].is_null() && body["uiAction"].is_null() && attachments.is_empty();
        let queue = crate::runtime_state::queue::Queue::new(&store, &runtime, &conversation_id);
        match id.as_str().filter(|_| valid).ok_or("queued_message_stale")
            .and_then(|id| queue.reserve(id, &raw_prompt, &cancel))
        {
            Ok(reservation) => Some(reservation),
            Err(code) => {
                return Err((super::code_http_status(code), json!({"error":code,"code":code})));
            }
        }
    } else { None };
    let mut prompt = raw_prompt.clone();
    let mut selected_expert_ids: Vec<String> = body.arr_any(&["selected_experts", "selectedExperts"])
        .into_iter().flatten()
        .filter_map(|v| v.as_str().or_else(|| v.str_any(&["agent_id", "agentId", "expert_id", "id"])))
        .map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)
        .collect();

    if let Some(ui_act) = body.get("ui_action").or_else(|| body.get("uiAction")).filter(|v| !v.is_null()) {
        if let Ok(act_json) = serde_json::to_string(ui_act) {
            prompt.push_str(&format!("\n\n[UI Action Context]\n{act_json}"));
        }
    }

    let mut cfg = load_active_config(&store);
    let (sess, conv_meta, conversation_settings) = match store.get_session(&conversation_id).and_then(|session| {
        let keys = [session_meta_key(&conversation_id), format!("conv_settings:{conversation_id}")];
        let mut values = store.get_kv_batch(&keys)?;
        Ok((session, values.remove(&keys[0]).unwrap_or_else(|| json!({})), values.remove(&keys[1])))
    }) {
        Ok(v) => v,
        Err(error) => {
            return Err((500, json!({"error": "storage_error", "message": error.to_string()})));
        }
    };

    let live_bot = crate::bot_conversation::conversation_bot_record(&store, &conversation_id);
    if let Some(ref bot) = live_bot {
        if !bot.enabled {
            return Err((403, json!({
                "error": "bot_paused", "code": "bot_paused", "message": "This Bot is paused."
            })));
        }
        if paired_mobile && !bot.mobile_accessible {
            return Err((403, json!({
                "error": "forbidden", "code": "forbidden", "message": "Bot unavailable"
            })));
        }
    }

    let effective_workspace_root = match crate::turn_context::turn_workspace(&store, sess.as_ref(), &suite.workspace_root) {
        Ok(root) => root,
        Err((code, message)) => {
            return Err((404, json!({"error": code, "message": message})));
        }
    };

    let mut settings = store.get_kv("agent_settings").ok().flatten().unwrap_or_else(|| json!({}));
    if let Some(obj) = settings.as_object_mut() {
        obj.entry("permission_profile").or_insert_with(|| json!(crate::web_api::global_default_permission_profile(&store).as_str()));
    }
    let explicit_body_profile = match crate::runtime_state::request_permission_profile(&body) {
        Ok(v) => v,
        Err(error) => {
            return Err((400, json!({"error": "invalid_permission_profile", "message": error})));
        }
    };
    let initial_profile = settings.get("permission_profile").and_then(Value::as_str)
        .and_then(|s| PermissionProfile::parse_strict(s).ok());
    let explicit_auto_recall = body.bool_any(&["memory_enabled", "memoryEnabled", "auto_recall_memory"]);
    let turn_policy = match crate::turn_context::resolve_session_turn_policy(
        &store, &cfg, &conversation_id, explicit_auto_recall, initial_profile, explicit_body_profile,
    ) {
        Ok(policy) => policy,
        Err(error) => {
            return Err((500, json!({"error": "storage_error", "message": error.to_string()})));
        }
    };
    let profile = turn_policy.effective_permission_profile;

    let explicit_conv_backend = conv_meta.bool_any(&["executionBackendExplicit", "execution_backend_explicit"]).unwrap_or(false);
    let explicit_conv_model = conv_meta.bool_any(&["modelExplicit", "model_explicit"]).unwrap_or(false);
    let explicit_conv_effort = conv_meta.bool_any(&["reasoningEffortExplicit", "reasoning_effort_explicit"]).unwrap_or(false);
    let live_bot_backend = live_bot.as_ref().and_then(|b| b.execution_backend.as_deref()).map(str::trim).filter(|s| !s.is_empty());
    let live_bot_model = live_bot.as_ref().and_then(|b| b.model_override.as_deref()).map(str::trim).filter(|s| !s.is_empty());
    let live_bot_effort = live_bot.as_ref().and_then(|b| b.reasoning_effort.as_deref()).map(str::trim).filter(|s| !s.is_empty());

    let turn_execution_backend = body.str_non_empty(&["execution_backend", "executionBackend", "backend_id", "backendId"])
        .or_else(|| {
            if live_bot.is_some() && !explicit_conv_backend {
                live_bot_backend
            } else {
                conv_meta.str_non_empty(&["execution_backend", "executionBackend"]).or(live_bot_backend)
            }
        })
        .map(ToString::to_string);
    let is_external_turn = crate::execution_backends::is_external_backend(turn_execution_backend.as_deref());
    let bot_matches_external_backend = is_external_turn
        && live_bot_backend.and_then(nola_types::canonical_execution_backend_id)
            == turn_execution_backend.as_deref().and_then(nola_types::canonical_execution_backend_id);
    let inherited_external_bot_model = bot_matches_external_backend.then_some(live_bot_model).flatten();
    let turn_execution_model = body.str_non_empty(&["execution_model", "executionModel"])
        .or_else(|| {
            if is_external_turn {
                if live_bot.is_some() && !explicit_conv_model {
                    inherited_external_bot_model
                } else {
                    conv_meta.str_non_empty(&["execution_model", "executionModel", "selectedModelId", "model_override"])
                        .or(inherited_external_bot_model)
                }
            } else {
                None
            }
        })
        .map(ToString::to_string);
    let turn_external_session_id = body.str_non_empty(&["external_session_id", "externalSessionId"]).map(ToString::to_string);
    if is_external_turn {
        if let Err(err) = crate::turn_context::ensure_external_agent_allowed(&turn_policy) {
            let message = err.strip_prefix("external_agents_denied:").map(str::trim).filter(|s| !s.is_empty()).unwrap_or(&err);
            return Err((403, json!({
                "error": "external_agents_denied", "code": "external_agents_denied", "message": message
            })));
        }
    }

    let effective = sess.as_ref().map(|s| crate::conversation_model::effective_session(&store, s, &conv_meta, conversation_settings.as_ref()));
    let plan_selection = chatgpt_plan_selection(&store, &cfg, effective.as_deref(), &body);
    let using_plan = !is_external_turn && plan_selection.is_some();
    if !using_plan && !is_external_turn {
        if let Err(e) = apply_conversation_model_selection(&store, &mut cfg, effective.as_deref(), &body) {
            return Err((400, json!({"ok": false, "error": e, "code": e})));
        }
    }
    let mut route = if is_external_turn {
        crate::turn_context::external_backend_route(
            turn_execution_backend.clone().unwrap_or_else(|| "external".into()),
            turn_execution_model.clone().unwrap_or_default(),
            None,
        )
    } else {
        let result = match plan_selection {
            Some((source, selection)) if local_trust => super::chatgpt_plan::route(&store, &source, &selection).map_err(str::to_owned),
            Some(_) => Err("chatgpt_plan_local_only".to_owned()),
            None => resolve_model_route(&cfg),
        };
        match result {
            Ok(r) => r,
            Err(e) => {
                return Err((400, json!({"error": e, "code": "model_not_configured"})));
            }
        }
    };
    let mut left_to_model = false;
    if !is_external_turn {
        left_to_model = crate::conversation_model::Selections::default().apply_overrides(&store, &mut route, conversation_settings.as_ref());
        crate::conversation_model::apply_intent(&mut route, &body);
        crate::config::ensure_fresh_route_credentials(&store, &mut route);
    }
    let sse_route_model = route.model.clone();
    let effective_effort = body.str_any(&["reasoningEffort", "reasoning_effort"])
        .map(str::trim).filter(|s| !s.is_empty())
        .or_else(|| {
            if live_bot.is_some() && !explicit_conv_effort {
                live_bot_effort.filter(|_| !left_to_model)
            } else {
                conv_meta.str_any(&["reasoningEffort", "reasoning_effort"]).map(str::trim).filter(|s| !s.is_empty()).or(live_bot_effort)
            }
        });
    if let Some(eff) = effective_effort {
        route.reasoning_effort = match eff.to_ascii_lowercase().as_str() {
            "automatic" | "auto" | "default" => None,
            "off" => Some("none".to_string()),
            _ => Some(eff.to_string()),
        };
    }
    let turn_reasoning_effort = route.reasoning_effort.clone();

    let takes = |mime: &str| nola_llm::takes_media(&route, mime);
    let (prepared_attachments, persisted_attachments) = stage_binary_attachments_for_turn(&effective_workspace_root, &attachments, is_external_turn, &takes);
    let turn_attachments = TurnAttachments::prepare(Vec::new(), &prepared_attachments, &takes, true);
    let fallback_routes = (!using_plan && !is_external_turn).then(|| crate::config::fallback_resolver(&cfg)).flatten();

    let main_agent_dispatch = body["expert_dispatch"].as_str() == Some("main_agent");
    let mut requested_experts = Vec::<Value>::new();
    if main_agent_dispatch {
        for target in &selected_expert_ids {
            match nola_engine::subagents::find_callable_expert(&store, target) {
                Ok(Some((expert, _))) => {
                    if !requested_experts.iter().any(|item| item["id"] == expert.id) {
                        requested_experts.push(json!({"id": expert.id, "name": expert.name}));
                    }
                }
                result => {
                    let detail = result.err().unwrap_or_else(|| format!("Unknown expert: {target}"));
                    return Err((409, json!({"code": "expert_unavailable", "error": detail})));
                }
            }
        }
    }
    // Known before the receipt is written: an edit of a chat that went on is refused, not half accepted.
    let replaced = match body.get("replacement") {
        None => None,
        Some(turns) => {
            let found = if let (Some(from), Some(latest)) = (turns["from_run_id"].as_str(), turns["latest_run_id"].as_str()) {
                store.turns_between_runs(&conversation_id, from, latest)
            } else if let (Some(from), Some(latest)) = (turns["fromSeq"].as_i64(), turns["latestUserSeq"].as_i64()) {
                store.is_last_question(&conversation_id, from, latest).map(|last| last.then_some((from, latest)))
            } else {
                return Err((400, json!({"error": "invalid_edit_boundary"})));
            };
            match found {
                Ok(Some(found)) => Some(found),
                Ok(None) => return Err((409, json!({"code": "conversation_revision_conflict", "error": "conversation_revision_conflict"}))),
                Err(error) => return Err((500, json!({"error": error.to_string()}))),
            }
        }
    };
    let mut paired_turn = match PairedTurnJournal::admit(&store, &host_id, &conversation_id, &body, &raw_prompt) {
        Ok(turn) => turn,
        Err(error) => return Err((409, json!({"error": error}))),
    };

    let runtime_run_id = paired_turn.as_ref()
        .and_then(|t| t.receipt.pointer("/identity/submission_id").and_then(Value::as_str).map(ToString::to_string))
        .unwrap_or_else(new_id);

    let public_run_id = paired_turn.is_none().then(|| runtime_run_id.clone());
    let user_event = json!({"run_id": &runtime_run_id, "content": &raw_prompt, "attachments": &persisted_attachments, "expertMentions": &requested_experts});
    let admitted = if let Some((from, latest)) = replaced {
        crate::daemon::host_run::replace_question(&store, &conversation_id, from, latest, user_event)
    } else if let Some(reservation) = queued {
        if let Err(code) = reservation.append(user_event, 50_000) {
            return Err((super::code_http_status(code), json!({"error":code,"code":code})));
        }
        Ok(true)
    } else {
        store.append_event(&conversation_id, "chat_user", user_event, 50_000).map(|_| true)
    };
    match admitted {
        Ok(true) => {}
        failed => {
            PairedTurnJournal::finish(paired_turn, &store, "failed", "", "");
            return Err(match failed {
                Err(error) => (500, json!({"error": error.to_string()})),
                _ => (409, json!({"code": "conversation_revision_conflict", "error": "conversation_revision_conflict"})),
            });
        }
    }

    let network_allowed = turn_policy.network_allowed;
    let workspace_trusted = profile == PermissionProfile::AllowAll;
    let effective_plan_mode = body.bool_any(&["plan_mode", "planMode"])
        .unwrap_or_else(|| nola_engine::is_plan_mode(&store, &conversation_id));
    let policy = crate::turn_context::hydrate_effective_policy(
        &store, &effective_workspace_root, suite.user_home.as_deref(), &turn_policy, network_allowed, effective_plan_mode,
    );
    let hooks = crate::web_api::load_configured_hooks(&store, &effective_workspace_root, suite.user_home.as_deref(), workspace_trusted);
    let auto_recall_memory = turn_policy.auto_recall_memory;

    if selected_expert_ids.is_empty() && raw_prompt.contains('@') {
        let mentions = nola_modules::parse_expert_mentions(&raw_prompt);
        if !mentions.is_empty() {
            let saved_experts = suite.list_records::<Value>("expert_peer").unwrap_or_default();
            for mention in mentions {
                let needle = mention.trim().to_ascii_lowercase();
                if needle.is_empty() { continue; }
                if let Some(eid) = saved_experts.iter().find(|e| {
                    !matches!(e.str_or(&["availability"], "active"), "disabled" | "archived")
                        && (e.str_any(&["id"]).is_some_and(|s| s.eq_ignore_ascii_case(&needle))
                            || e.str_any(&["name"]).is_some_and(|s| s.eq_ignore_ascii_case(&needle)))
                }).and_then(|e| e.str_any(&["id"])) {
                    if !selected_expert_ids.iter().any(|x| x == eid) {
                        selected_expert_ids.push(eid.to_string());
                    }
                }
            }
        }
    }

    // Multi-agent `@expert` room execution when `selectedExperts` is non-empty on legacy composers.
    if !main_agent_dispatch && !selected_expert_ids.is_empty() {
        let caller: Arc<dyn ModelCaller> = match crate::config::http_model_caller(300) {
            Ok(c) => Arc::new(c.with_fallbacks(fallback_routes)),
            Err(e) => {
                return Err((500, json!({"error": e.user_friendly_message()})));
            }
        };
        let (tx_room, rx_room) = mpsc::channel::<Vec<u8>>();
        if let Some(turn) = &paired_turn {
            send_sse(&tx_room, &json!({"type": "submission_receipt", "receipt": turn.receipt}), crypto_tok.as_deref());
        }
        let cancel_for_reader = Arc::clone(&cancel);
        let requested_room_id = body.str_non_empty(&["roomId", "room_id"]).map(ToString::to_string);
        std::thread::spawn(move || {
            let turn_guard = cancel_guard;
            runtime.begin_turn(&conversation_id, runtime_run_id.clone(), route.model.clone(), Arc::clone(&cancel));
            let room_attr = nola_types::ReplyAttribution::resolve(
                None, None, turn_execution_backend.as_deref(),
                (!route.model.is_empty()).then_some(route.model.as_str()),
            );
            runtime.set_turn_routing(
                &conversation_id,
                Some(turn_execution_backend.clone().unwrap_or_else(|| "nola".to_string())),
                turn_reasoning_effort,
                Some(room_attr),
            );
            let room_res = dispatch_selected_experts_parallel(
                &suite, caller, route, policy, &effective_workspace_root, &conversation_id,
                requested_room_id.as_deref(), &selected_expert_ids, &turn_attachments.render(&prompt, None),
                Arc::clone(&cancel),
            );
            let _commit_guard = crate::runtime_state::conversation_commit_guard();
            match room_res {
                Ok((room_id, replies)) => {
                    let mut sections = Vec::new();
                    for reply in &replies {
                        runtime.record_expert_reply(&conversation_id, reply.clone());
                        let expert_name = reply.str_or(&["expert_name", "name"], "Expert");
                        let content = reply.str_or(&["content"], "");
                        send_sse(&tx_room, &json!({
                            "type": "expert_reply", "session_id": conversation_id, "room_id": room_id,
                            "expert_id": reply.get("expert_id").cloned().unwrap_or(Value::Null),
                            "expert_name": expert_name, "role": reply.get("role").cloned().unwrap_or(Value::Null),
                            "content": content, "reply": reply
                        }), crypto_tok.as_deref());
                        if !content.trim().is_empty() {
                            sections.push(if replies.len() > 1 { format!("### @{expert_name}\n\n{content}") } else { content.to_string() });
                        }
                    }
                    let final_content = sections.join("\n\n");
                    let Some(artifact) = runtime.finish_turn_ok(&conversation_id, &final_content,
                        nola_types::TokenUsage::default(), cancel.load(Ordering::Acquire)) else { return };
                    let was_cancelled = artifact.cancelled;
                    let status = if was_cancelled {
                        "cancelled"
                    } else if final_content.is_empty() || replies.iter().any(|r| r["status"] != "completed") {
                        "incomplete"
                    } else {
                        "completed"
                    };
                    if session_accepts_turn_result(&store, &conversation_id, &tx_room, crypto_tok.as_deref()) {
                        let mut payload = json!({
                            "run_id": runtime_run_id, "content": final_content, "reasoning": "", "toolCalls": [], "uiSurfaces": [],
                            "status": status, "roomId": room_id, "expertReplies": replies
                        });
                        if !sse_route_model.is_empty() { payload["model_id"] = json!(sse_route_model); }
                        if let Some(ref b) = turn_execution_backend { payload["execution_backend"] = json!(b); }
                        if commit_assistant_turn(&store, &conversation_id, payload, paired_turn,
                            status, &final_content, "", &tx_room, crypto_tok.as_deref())
                        {
                            send_sse(&tx_room, &json!({
                                "type": "turn_completed", "session_id": conversation_id, "room_id": room_id,
                                "final_text": final_content, "expert_replies": replies, "status": status,
                                "cancelled": was_cancelled, "stop_reason": (status == "incomplete").then_some("incomplete")
                            }), crypto_tok.as_deref());
                        }
                    }
                }
                Err(e) => {
                    let _ = runtime.finish_turn_error(&conversation_id, e.clone());
                    if session_accepts_turn_result(&store, &conversation_id, &tx_room, crypto_tok.as_deref()) {
                        PairedTurnJournal::finish(paired_turn, &store, "failed", "", "");
                        let ce = nola_types::CanonicalError::from_code("room_turn_failed", e.clone());
                        send_sse(&tx_room, &json!({
                            "type": "error", "session_id": conversation_id, "message": e, "error_detail": ce
                        }), crypto_tok.as_deref());
                    }
                }
            }
            drop(turn_guard);
            let _ = tx_room.send(b"data: [DONE]\n\n".to_vec());
        });
        return Ok(StartedTurn { frames: rx_room, cancel: cancel_for_reader, resumable, run_id: public_run_id });
    }

    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    if let Some(turn) = &paired_turn {
        send_sse(&tx, &json!({"type": "submission_receipt", "receipt": turn.receipt}), crypto_tok.as_deref());
    }
    let (tx_ap_req, crypto_ap_req) = (tx.clone(), crypto_tok.clone());
    let (tx_ap_res, crypto_ap_res, cancel_ap_res) = (tx.clone(), crypto_tok.clone(), Arc::clone(&cancel));
    let approval_cb: ApprovalCallback = crate::turn_context::build_hub_approval_callback(
        store.clone(), runtime.interactions(), conversation_id.clone(), Some(runtime_run_id.clone()),
        effective_workspace_root.clone(), String::new(), Duration::from_secs(120), Arc::clone(&cancel), None,
        move |p| {
            let mut request = json!({
                "type": "permission_requested", "request_id": p.request_id, "tool": p.tool_name,
                "reason": p.reason, "risk_level": p.meta.risk_level, "allow_session_grant": p.meta.allow_session_grant,
                "target_preview": p.meta.target_preview, "suggested_prefix": p.meta.suggested_prefix,
                "safe_review_text": nola_engine::approval_review_text(p.tool_name, p.review_args),
                "supports_intervention": false, "arguments": p.review_args
            });
            crate::approval_words::describe(&mut request, p.tool_name, p.reason, locale);
            // Without a reader the request still waits in the hub, where every client shows it.
            tx_ap_req.send(encode_sse_frame(&request, crypto_ap_req.as_deref())).is_ok() || resumable
        },
        move |req_id, tool_name, decision, timed_out_or_cancelled| {
            let reason = if timed_out_or_cancelled {
                if cancel_ap_res.load(Ordering::SeqCst) { "cancelled" } else { "timeout" }
            } else if decision { "approved" } else { "denied" };
            send_sse(&tx_ap_res, &json!({
                "type": "permission_resolved", "request_id": req_id, "tool": tool_name,
                "allowed": decision, "reason": reason
            }), crypto_ap_res.as_deref());
        },
    );

    let (tx_q_req, crypto_q_req) = (tx.clone(), crypto_tok.clone());
    let (tx_q_res, crypto_q_res, cancel_q_res) = (tx.clone(), crypto_tok.clone(), Arc::clone(&cancel));
    let user_input_cb: UserInputCallback = crate::turn_context::build_hub_question_callback(
        runtime.interactions(), conversation_id.clone(), Some(runtime_run_id.clone()),
        Duration::from_secs(120), false, Arc::clone(&cancel), None,
        move |req_id, question, options| send_sse(&tx_q_req, &json!({
            "type": "user_question", "request_id": req_id, "question": question, "options": options
        }), crypto_q_req.as_deref()),
        move |req_id, answer, timed_out_or_cancelled| {
            let reason = if timed_out_or_cancelled {
                if cancel_q_res.load(Ordering::SeqCst) { "cancelled" } else { "timeout" }
            } else if answer.is_some() { "answered" } else { "dismissed" };
            send_sse(&tx_q_res, &json!({
                "type": "user_question_resolved", "request_id": req_id,
                "answered": answer.is_some(), "reason": reason
            }), crypto_q_res.as_deref());
        },
    );

    let agent_questions = Arc::clone(&user_input_cb);
    let client_id_for_device_tools = body.get("client_id").or_else(|| body.get("clientId"))
        .or_else(|| body.pointer("/device_bridge/client_id")).or_else(|| body.pointer("/deviceBridge/clientId"))
        .and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).unwrap_or("nola-client").to_string();
    let hybrid_device_tools = extract_hybrid_device_tool_specs(&body);
    let cancel_for_reader = Arc::clone(&cancel);

    std::thread::spawn(move || {
        let turn_guard = cancel_guard;
        let conv_id_c = conversation_id.clone();
        let crypto_ref = crypto_tok.as_deref();
        let turn_assistant_msg_id = paired_turn.as_ref()
            .and_then(|t| t.receipt.pointer("/identity/assistant_message_id").and_then(Value::as_str).map(ToString::to_string))
            .unwrap_or_else(|| runtime_run_id.clone());
        runtime.begin_turn(&conv_id_c, runtime_run_id.clone(), route.model.clone(), Arc::clone(&cancel));
        let initial_attribution_model = if is_external_turn {
            turn_execution_model.as_deref()
        } else {
            (!sse_route_model.is_empty()).then_some(sse_route_model.as_str())
        };
        runtime.set_turn_routing(
            &conv_id_c,
            Some(turn_execution_backend.clone().unwrap_or_else(|| "nola".to_string())),
            turn_reasoning_effort.clone(),
            Some(nola_types::ReplyAttribution::resolve(None, None, turn_execution_backend.as_deref(), initial_attribution_model)),
        );

        let conv_id_retry = conv_id_c.clone();
        let retry_frame = move |notice: &nola_llm::RetryNotice| {
            let mut frame = notice.to_event(locale.code());
            frame["session_id"] = json!(conv_id_retry);
            frame
        };
        let (tx_retry, crypto_retry, model_retry_frame) = (Mutex::new(tx.clone()), crypto_tok.clone(), retry_frame.clone());
        let caller: Arc<dyn ModelCaller> = match crate::config::http_model_caller(300) {
            Ok(c) => Arc::new(
                c.with_fallbacks(fallback_routes)
                    .with_retry_notice(move |notice| {
                        if let Ok(guard) = tx_retry.lock() { send_sse(&guard, &model_retry_frame(&notice), crypto_retry.as_deref()); }
                    }),
            ),
            Err(e) => {
                for j_frame in PairedTurnJournal::finish_and_frames(paired_turn, &store, "failed", "", "") {
                    send_sse(&tx, &j_frame, crypto_ref);
                }
                let ce = crate::reasons::told(&e, locale);
                let msg = ce.user_message.clone();
                let _ = runtime.finish_turn_error_canonical(&conv_id_c, ce.clone());
                let _ = store.append_event(&conv_id_c, "turn_failed", json!({
                    "type": "turn_failed", "session_id": conv_id_c, "run_id": runtime_run_id, "code": ce.code,
                    "message": msg, "error": msg, "raw_error": e.to_string(),
                    "error_detail": ce, "partial_text_len": 0
                }), 50_000);
                send_sse(&tx, &json!({
                    "type": "error", "session_id": conv_id_c, "code": ce.code,
                    "message": msg, "error": msg, "error_detail": ce
                }), crypto_ref);
                drop(turn_guard);
                let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                return;
            }
        };

        let suite = Arc::new(ModulesSuite::new(store.clone(), effective_workspace_root.clone(), suite.user_home.clone()));
        let mut registry = suite.tool_registry();
        let active_toolsets = crate::runtime_state::load_conversation_control_state(&store, &conv_id_c).active_toolset_ids;
        crate::orchestrator::tools::register_orchestration_tools(&mut registry, store.clone());
        if paired_mobile {
            crate::verify_runtime::register_mobile_verification_tool(&mut registry, store.clone());
        } else {
            crate::macos_productivity::register_macos_productivity_tools(&mut registry);
        }
        let discovered_mcp_tools = if is_external_turn {
            Vec::new()
        } else {
            crate::tool_catalog::register_mcp(&suite, &mut registry, &mcp_manager, Some(&cancel), &conversation_id, false)
        };
        let ui_authority_id = crate::web_api::ensure_source_store_epoch(&store);
        for (spec, capability) in hybrid_device_tools {
            registry.register(Arc::new(DeviceToolProxy {
                spec, conversation_id: conversation_id.clone(), run_id: Some(runtime_run_id.clone()),
                host_id: host_id.clone(), client_id: client_id_for_device_tools.clone(), capability,
                tx: tx.clone(), pending: runtime.interactions(), cancel: Arc::clone(&cancel), crypto_tok: crypto_tok.clone(),
            }));
        }
        let subagents = {
            let mut guard = subagent_manager.lock().unwrap();
            if let Some(existing) = guard.as_ref() {
                Arc::clone(existing)
            } else {
                crate::execution_backends::ensure_external_expert_runner_registered();
                let mgr = Arc::new(SubagentManager::new(store.clone(), Arc::clone(&caller)));
                let _ = mgr.reconcile_orphaned_tasks();
                *guard = Some(Arc::clone(&mgr));
                mgr
            }
        };
        let inbox = Arc::new(Mutex::new(Vec::<String>::new()));
        subagents.set_parent_inbox_for(&conversation_id, Arc::clone(&inbox));
        subagents.configure_parent_for(&conversation_id, nola_engine::ParentSessionConfig {
            route: route.clone(), policy: policy.clone(), hooks: hooks.clone(),
            parent_cancel: Some(Arc::clone(&cancel)), approval_callback: Some(Arc::clone(&approval_cb)),
            tool_factory: Some(crate::build_subagent_tool_factory(&suite, discovered_mcp_tools, active_toolsets.clone())),
        });
        subagents.set_source_delivery_check(Some(crate::check_source_delivery));
        register_subagent_tools(&subagents, &mut registry);
        let (cluster_bus, cluster_blackboard) = (subagents.cluster_bus(), subagents.cluster_blackboard());
        struct SubagentParentGuard { mgr: Arc<SubagentManager>, conversation_id: String }
        impl Drop for SubagentParentGuard { fn drop(&mut self) { self.mgr.clear_parent_for(&self.conversation_id); } }
        let _subagent_parent_guard = SubagentParentGuard { mgr: subagents, conversation_id: conversation_id.clone() };
        crate::register_media_generation_tools(&mut registry, Arc::new(store.clone()), None);
        nola_engine::register_cluster_tools(cluster_bus, cluster_blackboard, "", conversation_id.clone(), &mut registry);
        let planning = Arc::new(PlanningState::default());
        planning.set_user_input_callback(Some(user_input_cb));
        register_planning_tools(store.clone(), &planning, &mut registry);
        nola_modules::custom_tools::apply_active_toolsets(&store, &mut registry, &active_toolsets);
        drop(planning);

        let discloses_externally = caller.discloses_externally(&route);
        let mut ctx = ToolContext::new(&effective_workspace_root);
        let allow_read = !is_external_turn && registry.get("read_file").is_some();
        let prompt = turn_attachments.render(&prompt, allow_read.then_some(&mut ctx));
        let user_media = turn_attachments.media;
        let engine = crate::turn_context::conversation_engine(store.clone(), Arc::new(registry), caller);
        ctx.locale = locale.code();
        ctx.shell = shell_pipeline;
        ctx.pty = pty_manager;
        ctx.permission_profile = policy.profile;
        ctx.network_allowed = network_allowed;
        ctx.sandbox_mode = SandboxMode::from_env();
        ctx.browser = browser_manager;

        let mut frozen_blocks = build_frozen_system_blocks(&effective_workspace_root, &cfg);
        frozen_blocks.extend(collect_conversation_context_blocks(&store, &suite, &conversation_id, &settings, discloses_externally));
        if !requested_experts.is_empty() {
            frozen_blocks.push(crate::turn_context::delegation_block(json!(requested_experts)));
        }

        let run_cfg = AgentRunConfig {
            session_id: Some(conversation_id.clone()), resume: true, route,
            frozen_system_blocks: frozen_blocks,
            host_capabilities: HostCapabilities { interactive_user_input: true, network_allowed },
            policy, hooks, approval: Some(approval_cb), max_steps: 0,
            force_tool_set: ForceToolSet::Auto, stream: true, json_schema: None,
            cancel: Arc::clone(&cancel), auto_recall_memory, inbox: Some(inbox),
        };

        let ui_owner = nola_modules::a2ui::UiSurfaceOwner {
            authority_id: ui_authority_id, conversation_id: conv_id_c.clone(),
            participant_id: "assistant".into(), context_id: "conversation".into(),
            originating_run_id: runtime_run_id.clone(), message_id: turn_assistant_msg_id, part_id: String::new(),
        };
        let ui_surface_prefix = format!(
            "ui_{}",
            runtime_run_id.trim_start_matches("run-").chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect::<String>()
        );
        let mut ui_compiler = nola_modules::intelligent_ui::StreamingUiCompiler::with_surface_prefix(ui_surface_prefix.clone());
        let mut visible_text_acc = String::new();
        let mut committed_visible_text_len: usize = 0;
        let mut turn_image_attachments: Vec<Value> = Vec::new();

        // Hot-path SSE emitter: serializes `AgentEvent::TextDelta` directly without intermediate `serde_json::Value`.
        let emit_streaming_ui_output = |out: nola_modules::intelligent_ui::StreamingUiOutput,
                                        visible_text_acc: &mut String,
                                        paired_turn: &mut Option<PairedTurnJournal>| {
            if !out.visible_text_delta.is_empty() {
                visible_text_acc.push_str(&out.visible_text_delta);
                let filtered_ev = AgentEvent::TextDelta { delta: out.visible_text_delta };
                runtime.apply_event(&conv_id_c, &filtered_ev);
                if let Some(pt) = paired_turn.as_mut() {
                    for j_frame in pt.on_agent_event(&store, &filtered_ev) {
                        send_sse(&tx, &j_frame, crypto_ref);
                    }
                }
                if let Some(bytes) = encode_sse_serializable(&filtered_ev, crypto_ref) {
                    let _ = tx.send(bytes);
                }
            }
            for update in out.updates {
                let result = if update.is_delete {
                    nola_modules::a2ui::delete_ui_surface(&store, &conv_id_c, &update.surface_id)
                } else {
                    nola_modules::a2ui::render_ui_surface_for_owner(&store, ui_owner.clone(), &update.spec)
                };
                if let Ok(Some(snapshot)) = result {
                    if let Ok(val) = serde_json::to_value(&snapshot) {
                        runtime.record_ui_surface(&conv_id_c, val.clone());
                        if let Some(pt) = paired_turn.as_mut() {
                            for j_frame in pt.publish_ui_surface(&store, &snapshot) {
                                send_sse(&tx, &j_frame, crypto_ref);
                            }
                        }
                        send_sse(&tx, &json!({ "type": "ui_surface", "snapshot": val }), crypto_ref);
                    }
                }
            }
        };

        let on_sse_event = |mut ev: AgentEvent| {
            match &ev {
                AgentEvent::ModelRetry(notice) => return send_sse(&tx, &retry_frame(notice), crypto_ref),
                AgentEvent::StreamReset => {
                    ui_compiler = nola_modules::intelligent_ui::StreamingUiCompiler::with_surface_prefix(ui_surface_prefix.clone());
                    visible_text_acc.truncate(committed_visible_text_len.min(visible_text_acc.len()));
                }
                AgentEvent::TextDelta { delta } => {
                    emit_streaming_ui_output(ui_compiler.push_delta(delta), &mut visible_text_acc, &mut paired_turn);
                    return;
                }
                AgentEvent::ToolStarted { .. } => {
                    emit_streaming_ui_output(ui_compiler.finish(), &mut visible_text_acc, &mut paired_turn);
                    committed_visible_text_len = visible_text_acc.len();
                }
                AgentEvent::TurnCompleted { final_text, .. } => {
                    if visible_text_acc.is_empty() && ui_compiler.surface_count() == 0
                        && ui_compiler.active_surface_id().is_none() && !final_text.is_empty()
                    {
                        emit_streaming_ui_output(ui_compiler.push_delta(final_text), &mut visible_text_acc, &mut paired_turn);
                    }
                    emit_streaming_ui_output(ui_compiler.finish(), &mut visible_text_acc, &mut paired_turn);
                }
                _ => {}
            }
            if let AgentEvent::TurnCompleted { final_text, .. } = &mut ev {
                if ui_compiler.surface_count() > 0 || !visible_text_acc.is_empty() {
                    final_text.clone_from(&visible_text_acc);
                }
            }
            runtime.apply_event(&conv_id_c, &ev);
            if let Some(pt) = paired_turn.as_mut() {
                for j_frame in pt.on_agent_event(&store, &ev) {
                    send_sse(&tx, &j_frame, crypto_ref);
                }
            }
            if let AgentEvent::ToolFinished { is_error: false, effects, .. } = &ev {
                collect_image_effect_attachments(&conv_id_c, effects, &mut turn_image_attachments);
            }
            if matches!(ev, AgentEvent::TurnCompleted { .. }) {
                // Defer emitting `turn_completed` until after `chat_assistant` and terminal
                // journal frames are durably committed to SQLite so clients that immediately
                // refetch canonical history on `turn_completed` never race and wipe the reply.
                return;
            }
            if let Some(bytes) = encode_sse_serializable(&ev, crypto_ref) {
                let _ = tx.send(bytes);
            }
        };

        let mut external_reported_model = turn_execution_model.clone();
        let run_res = if is_external_turn {
            let ext_backend = turn_execution_backend.as_deref().unwrap_or("codex");
            let permissions = crate::agent_permissions::AgentPermissions::new(
                Some((&store, &conv_id_c)), &effective_workspace_root, run_cfg.policy, run_cfg.approval, Some(agent_questions), &cancel,
            );
            crate::turn_context::run_external_agent_as_engine_turn(
                &store, &conv_id_c, ext_backend, &prompt,
                if auto_recall_memory { &raw_prompt } else { "" }, &effective_workspace_root,
                turn_execution_model.as_deref(), turn_reasoning_effort.as_deref(),
                turn_external_session_id.as_deref(), &permissions, &cancel, true, on_sse_event,
                |sid| send_sse(&tx, &json!({
                    "type": "status", "title": ext_backend,
                    "detail": "external_session_started", "text": sid, "session_id": conv_id_c
                }), crypto_ref),
            ).map(|(res, model)| {
                if model.is_some() { external_reported_model = model; }
                res
            })
        } else {
            engine.run_with_media(&ctx, &prompt, user_media, run_cfg, on_sse_event)
        };

        emit_streaming_ui_output(ui_compiler.finish(), &mut visible_text_acc, &mut paired_turn);
        let effective_attribution_model = if is_external_turn {
            external_reported_model.as_deref()
        } else {
            (!sse_route_model.is_empty()).then_some(sse_route_model.as_str())
        };
        let turn_reply_attribution = nola_types::ReplyAttribution::resolve(
            None, None, turn_execution_backend.as_deref(), effective_attribution_model,
        );
        let format_tools = |tools: &[nola_engine::ToolCallRecord]| -> Vec<Value> {
            tools.iter().map(|t| t.to_legacy_web_json()).collect()
        };
        let _commit_guard = crate::runtime_state::conversation_commit_guard();

        let compiled_ui = ui_compiler.surface_count() > 0;
        let artifact = match &run_res {
            Ok(res) => {
                let clean = if compiled_ui || !visible_text_acc.is_empty() {
                    visible_text_acc.as_str()
                } else {
                    res.final_text.as_str()
                };
                runtime.finish_turn_ok(&conv_id_c, clean, res.usage.clone(), res.cancelled)
            }
            Err(err) => runtime.finish_turn_error_canonical(&conv_id_c, crate::reasons::told(err, locale)),
        };
        let Some(artifact) = artifact else {
            // The conversation was deleted while the provider was unwinding.
            drop(turn_guard);
            let _ = tx.send(b"data: [DONE]\n\n".to_vec());
            return;
        };
        let cancelled = artifact.cancelled;
        let reasoning = artifact.reasoning;
        let tool_calls = format_tools(&artifact.tool_calls);
        let ui_surfaces = artifact.ui_surfaces;
        match run_res {
            Err(e) if !cancelled => {
                let ce = crate::reasons::told(&e, locale);
                let friendly_msg = ce.user_message.clone();
                let partial_text = artifact.text;
                if session_accepts_turn_result(&store, &conv_id_c, &tx, crypto_ref) {
                    let terminal_frames = PairedTurnJournal::finish_and_frames(paired_turn, &store, "failed", &partial_text, &reasoning);
                    if !partial_text.trim().is_empty() || !reasoning.trim().is_empty()
                        || !tool_calls.is_empty() || !ui_surfaces.is_empty() || !turn_image_attachments.is_empty()
                    {
                        let mut err_payload = json!({
                            "run_id": runtime_run_id, "content": partial_text, "reasoning": reasoning, "toolCalls": tool_calls,
                            "uiSurfaces": ui_surfaces, "partial": true, "status": "failed", "error": friendly_msg
                        });
                        attach_turn_metadata(&mut err_payload, effective_attribution_model, turn_execution_backend.as_deref(), &turn_reply_attribution, &turn_image_attachments);
                        let _ = store.append_event(&conv_id_c, "chat_assistant", err_payload, 50_000);
                    }
                    let _ = store.append_event(&conv_id_c, "turn_failed", json!({
                        "type": "turn_failed", "session_id": conv_id_c, "run_id": runtime_run_id, "code": ce.code,
                        "message": friendly_msg, "error": friendly_msg, "raw_error": e.to_string(),
                        "error_detail": ce, "partial_text_len": partial_text.len()
                    }), 50_000);
                    for j_frame in terminal_frames { send_sse(&tx, &j_frame, crypto_ref); }
                    send_sse(&tx, &json!({
                        "type": "error", "session_id": conv_id_c, "code": ce.code,
                        "message": friendly_msg, "error": friendly_msg, "error_detail": ce
                    }), crypto_ref);
                }
            }
            outcome => {
                // A provider can report an error on interruption. Project the
                // same cancellation and partial output as a cooperative stop.
                let (steps, stop_reason) = outcome.map(|res| (res.steps, res.stop_reason)).unwrap_or_default();
                let final_content = if compiled_ui { visible_text_acc } else { artifact.text };
                let status = nola_engine::runtime::turn_completion_status(
                    cancelled, stop_reason.as_deref(), &final_content,
                    !ui_surfaces.is_empty() || !turn_image_attachments.is_empty(),
                );
                if session_accepts_turn_result(&store, &conv_id_c, &tx, crypto_ref) {
                    let reply_progress = artifact.reply_progress.filter(|_| status == "completed" && !compiled_ui);
                    let mut ok_payload = json!({
                        "run_id": runtime_run_id, "content": final_content, "reasoning": reasoning, "toolCalls": tool_calls,
                        "status": status, "stop_reason": stop_reason, "cancelled": cancelled,
                        "uiSurfaces": ui_surfaces, "usage": artifact.usage
                    });
                    if let Some(progress) = reply_progress {
                        ok_payload["reply_progress"] = json!(progress);
                    }
                    attach_turn_metadata(&mut ok_payload, effective_attribution_model, turn_execution_backend.as_deref(), &turn_reply_attribution, &turn_image_attachments);
                    if !commit_assistant_turn(&store, &conv_id_c, ok_payload, paired_turn,
                        status, &final_content, &reasoning, &tx, crypto_ref)
                    {
                        drop(turn_guard);
                        let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                        return;
                    }
                    // Echo the committed projection. A raw engine event precedes
                    // UI compilation and cannot know the final visible outcome.
                    let completed_ev = AgentEvent::TurnCompleted {
                        session_id: conv_id_c.clone(),
                        steps,
                        usage: artifact.usage.clone(),
                        final_text: final_content.clone(),
                        stop_reason,
                        cancelled,
                        status: Some(status.to_string()),
                    };
                    #[derive(serde::Serialize)]
                    struct TurnCompletion<'a> {
                        #[serde(flatten)]
                        event: &'a AgentEvent,
                        #[serde(skip_serializing_if = "Option::is_none")]
                        attachments: Option<&'a [Value]>,
                        #[serde(skip_serializing_if = "Option::is_none")]
                        reply_progress: Option<nola_engine::runtime::ReplyProgress>,
                    }
                    let completion = TurnCompletion {
                        event: &completed_ev,
                        attachments: (!turn_image_attachments.is_empty()).then_some(&turn_image_attachments),
                        reply_progress,
                    };
                    // Release turn slot BEFORE delivering terminal SSE completion so an immediate
                    // follow-up queued message from the client never hits conversation_busy.
                    drop(turn_guard);
                    if let Some(bytes) = encode_sse_serializable(&completion, crypto_ref) {
                        let _ = tx.send(bytes);
                    }
                    let _ = tx.send(b"data: [DONE]\n\n".to_vec());
                    return;
                }
            }
        }
        drop(turn_guard);
        let _ = tx.send(b"data: [DONE]\n\n".to_vec());
    });

    Ok(StartedTurn { frames: rx, cancel: cancel_for_reader, resumable, run_id: public_run_id })
}

pub(crate) fn media_mime_for_path(path: &Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        "mp4" | "m4v" => Some("video/mp4"),
        "webm" => Some("video/webm"),
        "mov" => Some("video/quicktime"),
        _ => None,
    }
}

pub(crate) fn collect_image_effect_attachments(
    conv_id: &str, effects: &[nola_types::ResourceEffect], out: &mut Vec<Value>,
) {
    for effect in effects {
        if !matches!(effect.operation, nola_types::ResourceOperation::Create | nola_types::ResourceOperation::Edit) {
            continue;
        }
        let raw_path = effect.uri.strip_prefix("file://").unwrap_or(effect.uri.as_str());
        let path = Path::new(raw_path);
        let Some(mime) = media_mime_for_path(path) else { continue };
        let canonical_uri = if effect.uri.starts_with("file://") {
            effect.uri.clone()
        } else {
            format!("file://{raw_path}")
        };
        let artifact_id = match &effect.transition {
            nola_types::VersionTransition::Created { after: nola_types::ContentVersion::Sha256(h) }
            | nola_types::VersionTransition::Modified { after: nola_types::ContentVersion::Sha256(h), .. }
                if !h.trim().is_empty() => h.clone(),
            _ => new_id(),
        };
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or(if mime.starts_with("video/") { "video.mp4" } else { "image.png" });
        let url = format!(
            "/api/chat/conversations/{}/artifacts/{}",
            super::paired::percent_encode_path_segment(conv_id),
            super::paired::percent_encode_path_segment(&artifact_id)
        );
        let entry = json!({
            "id": artifact_id, "name": name, "mimeType": mime,
            "mime_type": mime, "uri": canonical_uri, "url": url,
        });
        if let Some(existing) = out.iter_mut().find(|item| item.get("uri").and_then(Value::as_str) == Some(canonical_uri.as_str())) {
            *existing = entry;
        } else {
            out.push(entry);
        }
    }
}
