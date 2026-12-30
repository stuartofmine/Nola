// SPDX-License-Identifier: AGPL-3.0-only
//! Unified Core-owned `AgentEngine` multi-step turn pump for FFI (Apple) and JNI (Android).

use crate::core_llm_bridge::parse_tool_schema;
use crate::daemon::{automation_run, live_journal::LiveJournalPublisher};
use crate::json_args::JsonValueExt;
use crate::turn_attachments::{parse_media_array, TurnAttachments};

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nola_engine::runtime::ApprovalResolution;
use nola_engine::{
    register_planning_tools, AgentEvent, AgentRunConfig, ApprovalCallback,
    ForceToolSet, ModelCaller, PlanningState, UserInputCallback,
};
use nola_llm::{CallParams, LlmError};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler};
use nola_types::{
    new_id, now_ms, tool_presentation_meta, CanonicalError, CapabilityDomain, FrozenSystemBlock,
    GenerationParams, HistoryMessage, HostCapabilities, MediaAttachment, ModelRouteConfig,
    ModelStopReason, ModelStreamDelta, ModelToolCall, NormalizedModelResponse, PermissionProfile,
    StructuredModelRequest, TokenUsage, ToolExecutionResult, ToolSpec, ToolTier,
};
use serde_json::{json, Value};

/// Desktop-only built-in tools disabled automatically when `mobile_safe_builtins: true`.
const DESKTOP_ONLY_BUILTIN_TOOLS: &[&str] = &[
    "bash", "pty_exec", "browser", "computer", "lsp", "lsp_diagnostics",
    "git", "code_exec", "workspace_checkpoint",
];

/// Opaque handle for an active Core-owned `AgentEngine` turn pump.
pub struct CoreAgentTurnPump {
    rx: mpsc::Receiver<Value>,
    conversation_id: String,
    run_id: String,
    approval_prefix: String,
    cancel: Arc<AtomicBool>,
    pending: Arc<Mutex<BTreeMap<String, mpsc::Sender<Value>>>>,
    worker: Option<JoinHandle<()>>,
}

impl CoreAgentTurnPump {
    /// Launch a full `AgentEngine` turn against `store` and `suite`.
    pub fn start(
        store: Store,
        suite: Arc<ModulesSuite>,
        workspace_root: PathBuf,
        req_json: &Value,
    ) -> Result<Self, String> {
        Self::start_with_mcp(store, suite, workspace_root, req_json, None)
    }

    pub(crate) fn start_with_mcp(
        store: Store,
        suite: Arc<ModulesSuite>,
        workspace_root: PathBuf,
        req_json: &Value,
        mcp: Option<Arc<nola_mcp::McpManager>>,
    ) -> Result<Self, String> {
        crate::execution_backends::ensure_external_expert_runner_registered();
        crate::execution_backends::hydrate_external_provider_env_policies(&store);
        let parsed = parse_turn_request(&store, req_json)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let pending: Arc<Mutex<BTreeMap<String, mpsc::Sender<Value>>>> = Arc::new(Mutex::new(BTreeMap::new()));
        let next_req = Arc::new(AtomicU64::new(1));
        let (ev_tx, ev_rx) = mpsc::channel::<Value>();

        let (conversation_id, run_id) = (parsed.conversation_id.clone(), parsed.run_id.clone());
        let approval_prefix = format!("approval-{}-", new_id());
        let (worker_prefix, worker_cancel, worker_pending) =
            (approval_prefix.clone(), Arc::clone(&cancel), Arc::clone(&pending));
        let worker_name = format!(
            "nola-agent-turn-{}",
            parsed.run_id.chars().take(8).collect::<String>()
        );

        let worker = std::thread::Builder::new()
            .name(worker_name)
            .spawn(move || {
                run_agent_turn_worker(
                    store, suite, workspace_root, parsed, mcp, worker_cancel,
                    worker_pending, next_req, worker_prefix, ev_tx,
                );
            })
            .map_err(|e| format!("failed to spawn Core agent turn worker: {e}"))?;

        Ok(Self {
            rx: ev_rx, conversation_id, run_id,
            approval_prefix, cancel, pending, worker: Some(worker),
        })
    }

    /// Poll the next normalized event or host callback request, blocking up to `wait_ms`.
    pub fn poll(&self, wait_ms: u32) -> Value {
        let timeout = Duration::from_millis(u64::from(wait_ms).min(30_000));
        match self.rx.recv_timeout(timeout) {
            Ok(ev) => {
                if ev["kind"] == "approval_request"
                    && crate::shared_conversation_runtime().interactions()
                        .peek_approval(&self.conversation_id, ev.str_or(&["request_id"], ""))
                        .is_none()
                {
                    return json!({"kind": "idle"});
                }
                ev
            }
            Err(mpsc::RecvTimeoutError::Timeout) => json!({"kind": "idle"}),
            Err(mpsc::RecvTimeoutError::Disconnected) => json!({"kind": "eof"}),
        }
    }

    /// Deliver a client response (or streaming chunk) to a pending `request_id`.
    pub fn respond(&self, payload: &Value) -> Value {
        let Some(req_id) = payload.str_non_empty(&["request_id"]) else {
            return json!({"ok": false, "error": "missing request_id"});
        };
        if self.cancel.load(Ordering::Acquire)
            || payload.get("run_id").is_some_and(|s| s != &self.run_id)
            || payload.get("conversation_id").is_some_and(|id| {
                id.as_str().is_none_or(|s| !nola_types::same_session_id(s, &self.conversation_id))
            })
        {
            return json!({"ok": false, "error": "inactive_request_owner"});
        }
        if req_id.starts_with(&self.approval_prefix) {
            let Some(decision) = parse_approval_reply(payload) else {
                return json!({"ok": false, "error": "invalid_permission_decision"});
            };
            let interactions = crate::shared_conversation_runtime().interactions();
            let resolved = interactions.resolve_approval(&self.conversation_id, req_id, decision);
            return json!({"ok": resolved, "request_id": req_id});
        }
        let interactions = crate::shared_conversation_runtime().interactions();
        let q_answer = (!payload.bool_any(&["cancelled"]).unwrap_or(false))
            .then(|| payload.str_any(&["answer", "response", "text"]).map(ToString::to_string))
            .flatten();
        if interactions.resolve_question(Some(&self.conversation_id), req_id, q_answer) {
            return json!({"ok": true, "request_id": req_id});
        }
        if interactions.resolve_device_tool(Some(&self.conversation_id), req_id, payload.clone()) {
            return json!({"ok": true, "request_id": req_id});
        }
        let Some(tx) = self.pending.lock().ok().and_then(|map| map.get(req_id).cloned()) else {
            return json!({"ok": false, "error": format!("no pending host request for request_id '{req_id}'")});
        };
        match tx.send(payload.clone()) {
            Ok(()) => json!({"ok": true, "request_id": req_id}),
            Err(_) => json!({"ok": false, "error": format!("host request '{req_id}' is no longer waiting")}),
        }
    }

    /// Cooperatively cancel the running turn and wake any blocked host callback.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        let runtime = crate::shared_conversation_runtime();
        let _ = runtime.request_cancel_run(&self.conversation_id, &self.run_id);
        runtime.interactions()
            .cancel_conversation_for_run(&self.conversation_id, Some(&self.run_id), false);
        if let Ok(mut map) = self.pending.lock() { map.clear(); }
    }
}

impl Drop for CoreAgentTurnPump {
    fn drop(&mut self) {
        self.cancel();
        if let Some(handle) = self.worker.take() { let _ = handle.join(); }
    }
}

#[derive(Clone)]
struct HostCallbackBridge {
    ev_tx: mpsc::Sender<Value>,
    pending: Arc<Mutex<BTreeMap<String, mpsc::Sender<Value>>>>,
    next_req: Arc<AtomicU64>,
    cancel: Arc<AtomicBool>,
}

impl HostCallbackBridge {
    fn register(&self) -> (String, mpsc::Receiver<Value>) {
        let req_id = format!("req-{}-{}", self.next_req.fetch_add(1, Ordering::AcqRel), new_id());
        let (tx, rx) = mpsc::channel::<Value>();
        if let Ok(mut map) = self.pending.lock() { map.insert(req_id.clone(), tx); }
        (req_id, rx)
    }

    fn unregister(&self, req_id: &str) {
        if let Ok(mut map) = self.pending.lock() { map.remove(req_id); }
    }
}

/// `ModelCaller` bridging on-device inference (Apple MLX / Android llama.cpp).
struct LocalHostModelCaller {
    bridge: HostCallbackBridge,
    timeout: Duration,
}

impl ModelCaller for LocalHostModelCaller {
    fn discloses_externally(&self, _route: &ModelRouteConfig) -> bool { false }

    fn call(
        &self, route: &ModelRouteConfig, req: &StructuredModelRequest,
        stream: bool, on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.call_cancellable(route, req, &CallParams::default(), stream, on_delta)
    }

    fn call_cancellable(
        &self, route: &ModelRouteConfig, req: &StructuredModelRequest,
        call_params: &CallParams, stream: bool, on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let is_cancelled = || self.bridge.cancel.load(Ordering::Acquire)
            || call_params.cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire));
        if is_cancelled() { return Err(LlmError::Cancelled); }

        let (req_id, rx) = self.bridge.register();
        let system_prompt = req.frozen_system_prefix.iter()
            .map(|b| b.text.as_str()).filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n\n");
        let tools: Vec<Value> = req.prefix_stable_tools.iter().map(|t| json!({
            "type": "function",
            "function": {"name": t.name, "description": t.description, "parameters": t.parameters}
        })).collect();
        let event = json!({
            "kind": "local_model_request", "request_id": req_id, "model": route.model, "stream": stream,
            "system_prompt": system_prompt, "messages": serialize_structured_messages_for_local_host(req),
            "tools": tools, "max_output_tokens": req.max_output_tokens,
            "temperature": route.temperature, "top_p": route.top_p,
            "top_k": call_params.generation.top_k, "seed": call_params.generation.seed,
            "stop": call_params.generation.stop, "json_schema": req.json_schema,
        });
        if self.bridge.ev_tx.send(event).is_err() {
            self.bridge.unregister(&req_id);
            return Err(LlmError::Cancelled);
        }

        let deadline = Instant::now() + self.timeout;
        let (mut acc_text, mut acc_reasoning) = (String::new(), String::new());
        let mut tool_call_filter = nola_llm::adapter::InlineToolCallStreamFilter::new();
        let emit_segments = |on_delta: &mut dyn FnMut(ModelStreamDelta), segs: Vec<nola_llm::adapter::InlineStreamSegment>| {
            for seg in segs {
                match seg {
                    nola_llm::adapter::InlineStreamSegment::Text(t) if !t.is_empty() => on_delta(ModelStreamDelta::Text(t)),
                    nola_llm::adapter::InlineStreamSegment::Reasoning(r) if !r.is_empty() => on_delta(ModelStreamDelta::Reasoning(r)),
                    _ => {}
                }
            }
        };

        let outcome = loop {
            if is_cancelled() { break Err(LlmError::Cancelled); }
            if Instant::now() >= deadline { break Err(LlmError::Http("on-device local_model_request timed out".into())); }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(msg) => match msg.str_or(&["kind"], "completed") {
                    "text_delta" => if let Some(d) = msg.str_any(&["delta"]).filter(|s| !s.is_empty()) {
                        acc_text.push_str(d);
                        emit_segments(on_delta, tool_call_filter.push_segments(d));
                    },
                    "reasoning_delta" => if let Some(d) = msg.str_any(&["delta"]).filter(|s| !s.is_empty()) {
                        acc_reasoning.push_str(d);
                        on_delta(ModelStreamDelta::Reasoning(d.to_string()));
                    },
                    "error" => break if msg.bool_any(&["cancelled"]).unwrap_or(false) {
                        Err(LlmError::Cancelled)
                    } else {
                        Err(LlmError::Http(msg.str_or(&["error"], "local model failed").to_string()))
                    },
                    _ => {
                        let content = msg.str_any(&["content"]).map(ToString::to_string).unwrap_or_else(|| acc_text.clone());
                        let reasoning = msg.str_any(&["reasoning"]).filter(|s| !s.is_empty()).map(ToString::to_string)
                            .or_else(|| (!acc_reasoning.is_empty()).then(|| acc_reasoning.clone()));
                        let tool_calls = parse_local_tool_calls(msg.get("tool_calls"));
                        let stop_reason = match msg.str_or(&["stop_reason"], "") {
                            "tool_calls" | "tool_use" => ModelStopReason::ToolCalls,
                            "output_limit" | "max_tokens" | "length" => ModelStopReason::OutputLimit,
                            "content_filter" => ModelStopReason::ContentFilter,
                            _ if !tool_calls.is_empty() => ModelStopReason::ToolCalls,
                            _ => ModelStopReason::Stop,
                        };
                        emit_segments(on_delta, tool_call_filter.finish_segments());
                        break Ok(nola_llm::adapter::finalize_response(
                            msg.str_any(&["response_id"]).map(ToString::to_string),
                            Some(route.model.clone()), content, reasoning, tool_calls, stop_reason,
                            parse_token_usage(msg.get("usage")), None,
                        ));
                    }
                },
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break Err(LlmError::Cancelled),
            }
        };
        self.bridge.unregister(&req_id);
        outcome
    }
}

/// Proxy `ToolHandler` for OS-native device tools executed by the host shell.
/// Registers pending device tool requests in `InteractionHub` so snapshots, FIFO ordering,
/// and cancellation stay authoritative in Rust Core.
struct DeviceProxyToolHandler {
    spec: ToolSpec,
    ev_tx: mpsc::Sender<Value>,
    conversation_id: String,
    run_id: String,
    cancel: Arc<AtomicBool>,
    timeout: Duration,
}

impl ToolHandler for DeviceProxyToolHandler {
    fn spec(&self) -> ToolSpec { self.spec.clone() }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        if self.cancel.load(Ordering::Acquire) {
            return ToolExecutionResult::err_structured("device_tool_bridge_error", "cancelled", None);
        }
        let req_id = new_id();
        let expires_at_ms = now_ms().saturating_add(self.timeout.as_millis().min(i64::MAX as u128) as i64);
        let interactions = crate::shared_conversation_runtime().interactions();
        let rx = interactions.register_device_tool_for_run(
            req_id.clone(),
            self.conversation_id.clone(),
            Some(self.run_id.clone()),
            self.spec.schema.name.clone(),
            format!("{:?}", self.spec.domain).to_ascii_lowercase(),
            args.clone(),
            None,
            Some(expires_at_ms),
        );
        let req_ev = json!({
            "kind": "device_tool_request",
            "request_id": req_id,
            "conversation_id": self.conversation_id,
            "run_id": self.run_id,
            "tool_name": self.spec.schema.name,
            "arguments": args,
            "read_only": self.spec.read_only,
            "expires_at_ms": expires_at_ms,
        });
        if self.ev_tx.send(req_ev).is_err() {
            let _ = interactions.resolve_device_tool(Some(&self.conversation_id), &req_id, json!({"is_error": true, "error": "event receiver disconnected"}));
            return ToolExecutionResult::err_structured("device_tool_bridge_error", "event receiver disconnected", None);
        }
        let deadline = Instant::now() + self.timeout;
        let reply = loop {
            if self.cancel.load(Ordering::Acquire) {
                let _ = interactions.resolve_device_tool(Some(&self.conversation_id), &req_id, json!({"is_error": true, "error": "cancelled"}));
                break Err("cancelled".to_string());
            }
            if Instant::now() >= deadline {
                let _ = interactions.resolve_device_tool(Some(&self.conversation_id), &req_id, json!({"is_error": true, "error": "host callback timed out"}));
                break Err("host callback timed out".to_string());
            }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(val) => break Ok(val),
                Err(mpsc::RecvTimeoutError::Disconnected) => break Err("host callback cancelled or disconnected".to_string()),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        };
        match reply {
            Ok(reply) => {
                let media = parse_media_array(reply.get("media"));
                if reply.bool_any(&["is_error"]).unwrap_or(false) {
                    let code = reply.str_non_empty(&["error_code"]).unwrap_or("device_tool_failed");
                    let msg = reply.str_or(&["error", "output"], "device tool execution failed");
                    return ToolExecutionResult::err_structured(code, msg, None).with_media(media);
                }
                match reply.get("output") {
                    Some(Value::String(text)) => ToolExecutionResult::ok_text(text.clone()).with_media(media),
                    Some(other) if !other.is_null() => {
                        let summary = reply.str_any(&["summary"]).map(ToString::to_string)
                            .unwrap_or_else(|| serde_json::to_string(other).unwrap_or_else(|_| "{}".into()));
                        ToolExecutionResult::ok_structured(other.clone(), summary).with_media(media)
                    }
                    _ => ToolExecutionResult::ok_text("ok").with_media(media),
                }
            }
            Err(err) => ToolExecutionResult::err_structured("device_tool_bridge_error", err, None),
        }
    }
}

struct ParsedTurnRequest {
    conversation_id: String,
    locale: crate::tui::i18n::TuiLocale,
    goal_instruction: Option<Value>,
    /// The scheduled run this turn carries out. Nobody is there to answer a question.
    automation_lease: Option<Value>,
    run_id: String,
    user_message_id: String,
    assistant_message_id: String,
    persist_user_message: bool,
    queued_message_id: Option<String>,
    attachment_caption: Option<(String, String)>,
    attachments: Vec<Value>,
    is_edited_resend: bool,
    plan_mode: Option<bool>,
    resume: bool,
    prompt: String,
    media: Vec<MediaAttachment>,
    frozen_system_blocks: Vec<FrozenSystemBlock>,
    is_local_host_model: bool,
    has_connection: bool,
    route: ModelRouteConfig,
    generation: GenerationParams,
    device_tools: Vec<ToolSpec>,
    disable_builtin_tools: Vec<String>,
    mobile_safe_builtins: bool,
    permission_profile: PermissionProfile,
    turn_policy: crate::turn_context::ResolvedTurnPolicy,
    max_steps: usize,
    stream: bool,
    timeout_secs: u64,
    auto_recall_memory: bool,
    publish_live_journal: bool,
    supports_a2ui: bool,
    enable_approval_callback: bool,
    enable_user_input_callback: bool,
    network_allowed: bool,
    json_schema: Option<Value>,
    execution_backend: Option<String>,
    expert_id: Option<String>,
    expert_name: Option<String>,
}

fn parse_turn_request(store: &Store, req: &Value) -> Result<ParsedTurnRequest, String> {
    let obj = req.as_object().ok_or("Core agent turn request must be a JSON object")?;
    let media = parse_media_array(obj.get("media"));
    let attachments = obj.arr_any(&["attachments"]).cloned().unwrap_or_default();
    let prompt = obj.str_any(&["prompt", "user_message"]).map(ToString::to_string).unwrap_or_default();
    if prompt.trim().is_empty() && media.is_empty() && attachments.is_empty() {
        return Err("missing non-empty 'prompt'".into());
    }
    let raw_conversation_id = obj.str_non_empty(&["conversation_id", "session_id"]).map(ToString::to_string).unwrap_or_else(new_id);
    let conversation_id = crate::runtime_state::resolve_canonical_session_id(store, &raw_conversation_id);
    let run_id = obj.str_non_empty(&["run_id"]).map(ToString::to_string).unwrap_or_else(new_id);
    let user_message_id = obj.str_non_empty(&["user_message_id"]).map(ToString::to_string).unwrap_or_else(|| format!("{run_id}:user"));
    let assistant_message_id = obj.str_non_empty(&["assistant_message_id"]).map(ToString::to_string).unwrap_or_else(|| format!("{run_id}:assistant"));
    let is_edited_resend = obj.bool_any(&["is_edited_resend", "isEditedResend"]).unwrap_or(false);
    let plan_mode = obj.bool_any(&["plan_mode", "planMode"]);
    let resume = obj.bool_any(&["resume"]).unwrap_or(!is_edited_resend);

    let mut frozen_system_blocks = Vec::new();
    if let Some(sys) = obj.str_non_empty(&["system_prompt"]) {
        frozen_system_blocks.push(FrozenSystemBlock { id: "system_prompt".into(), text: sys.to_string() });
    }
    for (idx, block) in obj.arr_any(&["system_blocks"]).into_iter().flatten().enumerate() {
        let Some(text) = block.str_non_empty(&["text"]) else { continue };
        let id = block.str_non_empty(&["id"]).map(ToString::to_string).unwrap_or_else(|| format!("block_{idx}"));
        if id == "nola.main-expert-selection" {
            let selection: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
            let selected = selection.arr_any(&["selected_experts"]).map(Vec::as_slice).unwrap_or_default();
            frozen_system_blocks.extend(crate::turn_context::expert_blocks(store, selected.iter(), "", false)?);
        } else {
            frozen_system_blocks.push(FrozenSystemBlock { id, text: text.to_string() });
        }
    }
    if frozen_system_blocks.is_empty() {
        frozen_system_blocks.push(FrozenSystemBlock {
            id: "nola_default".into(),
            text: "You are Nola, a helpful, concise, and accurate AI assistant.".into(),
        });
    }
    if obj.bool_any(&["supports_visual_diagrams"]).unwrap_or(true)
        && !frozen_system_blocks.iter().any(|b| b.text.contains("Visual diagrams (priority:"))
    {
        frozen_system_blocks.push(FrozenSystemBlock {
            id: "nola_visual_guidance".into(),
            text: crate::config::VISUAL_DIAGRAM_GUIDANCE.trim_end().to_string(),
        });
    }
    if !frozen_system_blocks.iter().any(|b| b.id == "conversation_knowledge") {
        if let Some(block) = crate::web_api::conversation_knowledge_block(store, &conversation_id) {
            frozen_system_blocks.push(block);
        }
    }

    let (is_local_host_model, route) = parse_route_config(store, &conversation_id, obj.get("route"))?;
    // A bare endpoint and a device callback are execution details, not
    // persisted connection IDs. Only a named connection can seed a new row.
    let has_connection = obj.get("route").and_then(Value::as_object)
        .is_some_and(|route| route.str_non_empty(&["connection_id"]).is_some());
    let generation = crate::core_llm_bridge::parse_generation(obj)?;
    let device_tools = obj.arr_any(&["device_tools"]).into_iter().flatten().filter_map(|raw| {
        let schema = parse_tool_schema(raw)?;
        let read_only = raw.bool_any(&["read_only"]).unwrap_or(false);
        let tier = match raw.str_any(&["tier"]) {
            Some("deferred") => ToolTier::Deferred,
            Some("interactive_only") => ToolTier::InteractiveOnly,
            _ => ToolTier::Core,
        };
        let domain = match raw.str_any(&["domain"]) {
            Some("files_read") => CapabilityDomain::FilesRead,
            Some("files_write") => CapabilityDomain::FilesWrite,
            Some("network") => CapabilityDomain::Network,
            Some("memory") => CapabilityDomain::Memory,
            Some("interactive_ui") => CapabilityDomain::InteractiveUi,
            _ if read_only => CapabilityDomain::System,
            _ => CapabilityDomain::Process,
        };
        Some(ToolSpec { schema, tier, domain, read_only })
    }).collect();

    let disable_builtin_tools = obj.arr_any(&["disable_builtin_tools"]).into_iter().flatten()
        .filter_map(|v| v.as_str().map(str::trim)).filter(|s| !s.is_empty()).map(ToString::to_string).collect();
    if let Some(bot) = crate::bot_conversation::conversation_bot_record(store, &conversation_id) {
        if !bot.enabled {
            return Err("bot_paused".into());
        }
    }
    let cfg = crate::config::load_active_config(store);
    let turn_policy = crate::turn_context::resolve_session_turn_policy(
        store, &cfg, &conversation_id, obj.bool_any(&["memory_enabled", "memoryEnabled", "auto_recall_memory"]),
        None, crate::runtime_state::request_permission_profile(req)?,
    ).map_err(|error| error.to_string())?;
    let automation_lease = obj.get("automation_lease").filter(|v| v.is_object()).cloned();
    let publish_live_journal = automation_lease.is_some() || obj.bool_any(&["publish_live_journal"]).unwrap_or(true);

    Ok(ParsedTurnRequest {
        locale: crate::continuity::locale(obj.str_non_empty(&["locale"])),
        goal_instruction: obj.get("goal_instruction").filter(|v| !v.is_null()).cloned(),
        conversation_id, run_id, user_message_id, assistant_message_id,
        persist_user_message: automation_lease.is_some() || obj.bool_any(&["persist_user_message"]).unwrap_or(publish_live_journal),
        queued_message_id: obj.get("queued_message_id").filter(|v| !v.is_null())
            .map(|id| id.as_str().unwrap_or_default().to_owned()),
        attachment_caption: obj.str_any(&["user_content_json"]).and_then(|raw| {
            let meta = serde_json::from_str::<Value>(raw).ok()?;
            let payload = meta["nola.attachments"].as_str().filter(|s| !s.is_empty())?;
            let caption = meta.str_any(&["displayText", "nola.displayMessage"])?;
            Some((caption.to_owned(), payload.to_owned()))
        }),
        attachments, is_edited_resend, plan_mode, resume, prompt, media, frozen_system_blocks,
        is_local_host_model, has_connection, route, generation, device_tools, disable_builtin_tools,
        mobile_safe_builtins: obj.bool_any(&["mobile_safe_builtins"]).unwrap_or(false),
        permission_profile: turn_policy.effective_permission_profile,
        auto_recall_memory: turn_policy.auto_recall_memory,
        network_allowed: turn_policy.network_allowed && obj.bool_any(&["network_allowed"]).unwrap_or(true),
        turn_policy,
        max_steps: obj.u64_any(&["max_steps"]).map(|n| n as usize).unwrap_or(24),
        stream: obj.bool_any(&["stream"]).unwrap_or(true),
        timeout_secs: obj.u64_any(&["timeout_secs"]).unwrap_or(180).clamp(10, 900),
        publish_live_journal,
        supports_a2ui: obj.bool_any(&["supports_a2ui", "supportsA2ui"]).unwrap_or(true),
        enable_approval_callback: automation_lease.is_none() && obj.bool_any(&["enable_approval_callback"]).unwrap_or(true),
        enable_user_input_callback: automation_lease.is_none() && obj.bool_any(&["enable_user_input_callback"]).unwrap_or(true),
        automation_lease,
        json_schema: obj.get("json_schema").cloned().filter(|v| !v.is_null()),
        execution_backend: obj.str_non_empty(&["execution_backend", "executionBackend"]).map(ToString::to_string),
        expert_id: obj.str_non_empty(&["expert_id", "expertId"]).map(ToString::to_string),
        expert_name: obj.str_non_empty(&["expert_name", "expertName"]).map(ToString::to_string),
    })
}

fn parse_route_config(store: &Store, conversation: &str, raw_route: Option<&Value>) -> Result<(bool, ModelRouteConfig), String> {
    let Some(obj) = raw_route.and_then(Value::as_object) else {
        let active_cfg = crate::config::load_active_config(store);
        let session = store.get_session(conversation).map_err(|e| e.to_string())?;
        let mut route = crate::conversation_model::stored_route(store, &active_cfg, session.as_ref())?;
        crate::config::ensure_fresh_route_credentials(store, &mut route);
        return Ok((false, route));
    };
    let mode = obj.str_any(&["mode"]).map(str::trim).unwrap_or("");
    let endpoint = obj.str_any(&["endpoint", "base_url"]).map(str::trim).unwrap_or("");
    let is_local_host = mode.eq_ignore_ascii_case("local_host")
        || mode.eq_ignore_ascii_case("local")
        || (mode.is_empty() && endpoint.is_empty());
    let model = obj.str_non_empty(&["model"]).unwrap_or(if is_local_host { "local-device" } else { "" }).to_string();
    if model.is_empty() { return Err("missing non-empty 'route.model'".into()); }
    if crate::model_control::chatgpt_plan::is_plan_reference(endpoint)
        || crate::model_control::chatgpt_plan::is_plan_reference(&model)
    {
        let route = crate::model_control::chatgpt_plan::native_route(store, obj, endpoint, &model)?;
        return Ok((false, route));
    }
    if !is_local_host && endpoint.is_empty() {
        return Err("missing non-empty 'route.endpoint' for remote route".into());
    }
    let mut route = crate::core_llm_bridge::native_route(
        store, obj, if is_local_host { "" } else { endpoint }, &model,
        if is_local_host { "local_host" } else { "core_agent_turn" },
    )?;
    route.prompt_cache_key.get_or_insert_with(|| {
        let id = obj.str_non_empty(&["connection_id"]).unwrap_or(if is_local_host { "local_host" } else { "core" });
        format!("nola-v2-{id}")
    });
    if !is_local_host { crate::config::ensure_fresh_route_credentials(store, &mut route); }
    Ok((is_local_host, route))
}

#[allow(clippy::too_many_arguments)]
fn run_agent_turn_worker(
    store: Store,
    suite: Arc<ModulesSuite>,
    workspace_root: PathBuf,
    req: ParsedTurnRequest,
    mcp: Option<Arc<nola_mcp::McpManager>>,
    cancel: Arc<AtomicBool>,
    pending: Arc<Mutex<BTreeMap<String, mpsc::Sender<Value>>>>,
    next_req: Arc<AtomicU64>,
    approval_prefix: String,
    ev_tx: mpsc::Sender<Value>,
) {
    let bridge = HostCallbackBridge { ev_tx: ev_tx.clone(), pending, next_req, cancel: Arc::clone(&cancel) };
    let caller: Arc<dyn ModelCaller> = if req.is_local_host_model {
        Arc::new(LocalHostModelCaller { bridge: bridge.clone(), timeout: Duration::from_secs(req.timeout_secs) })
    } else {
        match crate::config::http_model_caller(req.timeout_secs) {
            Ok(http_caller) => {
                let (retries, locale) = (Mutex::new(ev_tx.clone()), req.locale.code());
                Arc::new(http_caller.with_generation(req.generation.clone()).with_retry_notice(move |notice| {
                    if let Ok(events) = retries.lock() { let _ = events.send(retry_event(&notice, locale)); }
                }))
            }
            Err(e) => {
                let canon = crate::reasons::told(&e, req.locale);
                let _ = ev_tx.send(json!({
                    "kind": "turn_failed", "error": canon.user_message,
                    "canonical_error": canon, "error_detail": canon, "cancelled": false,
                }));
                return;
            }
        }
    };

    let emit_turn_failed = |canon: CanonicalError, cancelled: bool| {
        let canon = crate::reasons::told(canon, req.locale);
        let _ = ev_tx.send(json!({
            "kind": "turn_failed", "session_id": req.conversation_id, "run_id": req.run_id,
            "error": canon.user_message, "canonical_error": canon, "error_detail": canon, "cancelled": cancelled,
        }));
    };
    if let Err((code, message)) = crate::continuity::authorize(&store, &req.conversation_id) {
        emit_turn_failed(CanonicalError::from_code(code, message), false);
        return;
    }
    let effective_workspace_root = match crate::turn_context::live_turn_workspace(&store, &req.conversation_id, &workspace_root) {
        Ok(root) => root,
        Err((code, message)) => {
            emit_turn_failed(CanonicalError::from_code(code, message), false);
            return;
        }
    };

    // Resolve workspace-local skills and plugin servers in the same directory as the turn.
    let suite = Arc::new(ModulesSuite::new(store.clone(), effective_workspace_root.clone(), suite.user_home.clone()));
    let mut reg = suite.tool_registry();
    if let Some(manager) = mcp.filter(|_| req.network_allowed && !crate::execution_backends::is_external_backend(req.execution_backend.as_deref())) {
        let mobile = req.mobile_safe_builtins || cfg!(any(target_os = "android", target_os = "ios"));
        crate::tool_catalog::register_mcp(&suite, &mut reg, &manager, Some(&cancel), &req.conversation_id, mobile);
    }
    let ui_authority_id = crate::web_api::ensure_source_store_epoch(&store);
    crate::orchestrator::tools::register_orchestration_tools(&mut reg, store.clone());
    crate::register_media_generation_tools(&mut reg, Arc::new(store.clone()), None);

    let planning_state = Arc::new(PlanningState::default());
    register_planning_tools(store.clone(), &planning_state, &mut reg);
    if req.enable_user_input_callback {
        let (owner, run, events) = (req.conversation_id.clone(), req.run_id.clone(), ev_tx.clone());
        let cb: UserInputCallback = crate::turn_context::build_hub_question_callback(
            crate::shared_conversation_runtime().interactions(),
            req.conversation_id.clone(),
            Some(req.run_id.clone()),
            Duration::from_secs(300),
            true,
            Arc::clone(&cancel),
            None,
            move |request_id, question, options| {
                let _ = events.send(json!({
                    "kind": "user_question",
                    "request_id": request_id,
                    "conversation_id": owner,
                    "run_id": run,
                    "question": question,
                    "options": options,
                }));
            },
            |_, _, _| {},
        );
        planning_state.set_user_input_callback_for_session(&req.conversation_id, Some(cb));
    }
    if req.mobile_safe_builtins {
        for name in DESKTOP_ONLY_BUILTIN_TOOLS { reg.unregister(name); }
    } else {
        crate::macos_productivity::register_macos_productivity_tools(&mut reg);
    }
    for name in &req.disable_builtin_tools { reg.unregister(name); }
    for spec in &req.device_tools {
        reg.register(Arc::new(DeviceProxyToolHandler {
            spec: spec.clone(),
            ev_tx: ev_tx.clone(),
            conversation_id: req.conversation_id.clone(),
            run_id: req.run_id.clone(),
            cancel: Arc::clone(&cancel),
            timeout: Duration::from_secs(req.timeout_secs),
        }));
    }
    let control = crate::runtime_state::load_conversation_control_state(&store, &req.conversation_id);
    nola_modules::custom_tools::apply_active_toolsets(&store, &mut reg, &control.active_toolset_ids);

    let approval_cb: Option<ApprovalCallback> = req.enable_approval_callback.then(|| {
        let (owner, run, events) = (req.conversation_id.clone(), req.run_id.clone(), ev_tx.clone());
        crate::turn_context::build_hub_approval_callback(
            store.clone(), crate::shared_conversation_runtime().interactions(),
            req.conversation_id.clone(), Some(req.run_id.clone()), effective_workspace_root.clone(),
            approval_prefix, Duration::from_secs(300), Arc::clone(&cancel), None,
            move |p| events.send(json!({
                "kind": "approval_request", "request_id": p.request_id,
                "conversation_id": owner, "run_id": run, "tool": p.tool_name,
                "arguments": p.review_args, "reason": p.reason,
                "allow_session_grant": p.meta.allow_session_grant, "risk_level": p.meta.risk_level,
                "target_preview": p.meta.target_preview, "expires_at_ms": p.expires_at_ms,
            })).is_ok(),
            |_, _, _, _| {},
        )
    });

    let effective_plan_mode = req.plan_mode.unwrap_or_else(|| nola_engine::is_plan_mode(&store, &req.conversation_id));
    if let Some(explicit) = req.plan_mode {
        if store.get_kv(&format!("plan_mode:{}", req.conversation_id)).ok().flatten().is_some()
            && nola_engine::is_plan_mode(&store, &req.conversation_id) != explicit
        {
            let _ = nola_engine::set_plan_mode(&store, &req.conversation_id, explicit);
        }
    }
    let user_home = suite.user_home.clone().or_else(|| {
        std::env::var_os("HOME").filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
            .or_else(|| {
                let combined = format!("{}{}", std::env::var("HOMEDRIVE").ok()?, std::env::var("HOMEPATH").ok()?);
                (!combined.trim().is_empty()).then(|| PathBuf::from(combined))
            })
    });
    let mut policy = crate::turn_context::hydrate_effective_policy(
        &store, &effective_workspace_root, user_home.as_deref(), &req.turn_policy, req.network_allowed, effective_plan_mode,
    );
    policy.profile = req.permission_profile;
    let hooks = crate::web_api::load_configured_hooks(&store, &effective_workspace_root, user_home.as_deref(), policy.workspace_trusted);

    let mut frozen_system_blocks = req.frozen_system_blocks.clone();
    if req.goal_instruction.is_none() && !frozen_system_blocks.iter().any(|b| b.id == "conversation_goal") {
        if let Some(block) = crate::web_api::conversation_goal_block(&store, &req.conversation_id) {
            frozen_system_blocks.push(block);
        }
    }
    if !frozen_system_blocks.iter().any(|b| b.conversation_source_id().is_some()) {
        frozen_system_blocks.extend(nola_modules::source_access::conversation_source_blocks(
            &store, &req.conversation_id, caller.discloses_externally(&req.route),
        ));
    }
    if !frozen_system_blocks.iter().any(|b| b.id == "available_subagent_experts") {
        if let Some(block) = crate::web_api::available_subagent_experts_block(&suite) {
            frozen_system_blocks.push(block);
        }
    }

    let mut run_cfg = AgentRunConfig {
        session_id: Some(req.conversation_id.clone()), resume: req.resume, route: req.route.clone(),
        frozen_system_blocks,
        host_capabilities: HostCapabilities {
            interactive_user_input: req.enable_user_input_callback, network_allowed: req.network_allowed,
        },
        policy, hooks, approval: approval_cb, max_steps: req.max_steps,
        force_tool_set: ForceToolSet::default(), stream: req.stream, json_schema: req.json_schema.clone(),
        cancel: Arc::clone(&cancel), auto_recall_memory: req.auto_recall_memory, inbox: None,
    };

    let mut ctx = ToolContext::new(&effective_workspace_root)
        .with_session_id(req.conversation_id.clone())
        .with_cancel(Arc::clone(&cancel));
    ctx.permission_profile = req.permission_profile;
    ctx.network_allowed = req.network_allowed;
    ctx.interactive_user_input = req.enable_user_input_callback;

    let runtime = crate::shared_conversation_runtime();
    if crate::execution_backends::is_external_backend(req.execution_backend.as_deref()) {
        emit_turn_failed(
            CanonicalError::from_code(
                "unsupported_execution_backend",
                format!(
                    "External execution backend '{}' cannot fall back to the embedded Nola chat model",
                    req.execution_backend.as_deref().unwrap_or("")
                ),
            ),
            false,
        );
        return;
    }
    // Reserve the per-conversation turn slot BEFORE acquiring global CONTROL_COMMITS so the
    // lock order is strictly (turn_slot -> CONTROL_COMMITS) at both turn start and turn finish,
    // eliminating AB-BA deadlocks and 3s global stalls on Stop->Send / Steer.
    if !runtime.try_reserve_turn_wait_if_cancelling(&req.conversation_id, Arc::clone(&cancel), std::time::Duration::from_secs(3)) {
        emit_turn_failed(CanonicalError::from_code("conversation_busy", "Conversation already has an active turn"), false);
        return;
    }

    let checkpoint = cfg!(unix) && req.publish_live_journal && req.persist_user_message;
    let checkpoint_key = format!("embedded_turn:{}", req.conversation_id);
    struct EmbeddedTurnSlotGuard {
        permit: Option<crate::continuity::TurnPermit>,
        runtime: Arc<nola_engine::ConversationRuntime>,
        store: Store,
        conversation_id: String,
        cancel_flag: Arc<AtomicBool>,
        checkpoint_key: Option<String>,
        run_id: String,
        assistant_message_id: String,
        automation: Option<String>,
    }
    impl Drop for EmbeddedTurnSlotGuard {
        fn drop(&mut self) {
            if self.automation.is_some() {
                automation_run::close_unfinished(&self.store, &json!({
                    "conversation_id": self.conversation_id, "run_id": self.run_id,
                    "assistant_message_id": self.assistant_message_id, "automation_occurrence_id": self.automation,
                }));
            }
            if let Some(ref key) = self.checkpoint_key {
                let _ = self.store.with_write_tx(|tx| {
                    if let Some(owner) = tx.get_kv(key)? {
                        if owner["run_id"] == self.run_id && owner["assistant_message_id"] == self.assistant_message_id {
                            tx.delete_kv(key)?;
                        }
                    }
                    Ok(())
                });
            }
            self.permit.take();
            self.runtime.release_turn_slot(&self.conversation_id, &self.cancel_flag);
        }
    }
    let mut turn_guard = EmbeddedTurnSlotGuard {
        permit: None, runtime: Arc::clone(&runtime), store: store.clone(), conversation_id: req.conversation_id.clone(),
        cancel_flag: Arc::clone(&cancel), checkpoint_key: checkpoint.then(|| checkpoint_key.clone()),
        run_id: req.run_id.clone(), assistant_message_id: req.assistant_message_id.clone(), automation: None,
    };
    let admission = crate::runtime_state::conversation_commit_guard();

    match crate::continuity::TurnPermit::reserve(&store, &req.conversation_id) {
        Ok(permit) => turn_guard.permit = Some(permit),
        Err((code, message)) => {
            emit_turn_failed(CanonicalError::from_code(code, message), false);
            return;
        }
    }
    let queued_reservation = if let Some(id) = &req.queued_message_id {
        let valid = req.goal_instruction.is_none()
            && !req.is_edited_resend
            && req.attachments.is_empty()
            && req.attachment_caption.is_none()
            && req.media.is_empty();
        let queue = crate::runtime_state::queue::Queue::new(&store, &runtime, &req.conversation_id);
        match valid
            .then(|| queue.reserve(id, &req.prompt, &cancel))
            .transpose()
        {
            Ok(Some(res)) => Some(res),
            _ => {
                emit_turn_failed(CanonicalError::from_code("queued_message_stale", "queued_message_stale"), false);
                return;
            }
        }
    } else {
        None
    };
    let execution = if let Some(instruction) = &req.goal_instruction {
        let lease = match crate::conversation_goals::begin_device_execution(
            &store, &req.conversation_id, &req.run_id, &req.assistant_message_id, instruction,
            &effective_workspace_root, Arc::clone(&cancel),
        ) {
            Ok(lease) => lease,
            Err(error) => {
                emit_turn_failed(CanonicalError::from_code("goal_revision_conflict", &error), false);
                return;
            }
        };
        if req.prompt != lease.objective() {
            emit_turn_failed(CanonicalError::from_code("goal_ownership_mismatch", "goal_ownership_mismatch"), false);
            return;
        }
        lease.register(&mut reg);
        run_cfg.frozen_system_blocks.push(lease.instructions());
        Some(lease)
    } else { None };
    let mut control_state = crate::runtime_state::load_conversation_control_state(&store, &req.conversation_id);
    control_state.plan_mode = effective_plan_mode;
    let automation_occurrence = req.automation_lease.as_ref().and_then(|lease| lease["occurrence_id"].as_str()).map(str::to_owned);
    if req.persist_user_message {
        let created_at_ms = now_ms();
        let mut event = json!({
            "id": req.user_message_id, "role": "user", "content": req.prompt, "created_at_ms": created_at_ms,
        });
        if let Some((caption, payload)) = &req.attachment_caption {
            event["display_text"] = json!(caption);
            event["attachment_payload"] = json!(payload);
        }
        if !req.attachments.is_empty() { event["attachments"] = json!(req.attachments); }
        if req.is_edited_resend { event["is_edited_resend"] = json!(true); }
        if let Err(error) = store.with_write_tx(|tx| {
            if tx.conversation_deleted(&req.conversation_id)? {
                return Err(nola_store::StoreError::Other("conversation_deleted".into()));
            }
            match tx.get_session(&req.conversation_id)? {
                None => {
                    tx.upsert_session(&nola_types::Session {
                        id: req.conversation_id.clone(),
                        title: nola_engine::conversation_title::message_title(&event).unwrap_or_default(),
                        workspace_root: workspace_root.display().to_string(),
                        model_connection: req.has_connection.then(|| req.route.connection_id.clone()),
                        model_id: req.has_connection.then(|| req.route.model.clone()),
                        created_at_ms, updated_at_ms: created_at_ms,
                    })?;
                }
                Some(mut sess) => {
                    let visible = nola_engine::conversation_title::user_display_text(&event);
                    if let Some(new_title) = nola_engine::conversation_title::auto_title_if_placeholder(
                        tx,
                        &req.conversation_id,
                        Some(&sess.title),
                        visible,
                    )? {
                        if !new_title.is_empty() && new_title != sess.title {
                            sess.title = new_title;
                            sess.updated_at_ms = created_at_ms;
                            tx.upsert_session(&sess)?;
                        }
                    }
                }
            }
            let user = tx.append_event(&req.conversation_id, "user_message", event, 50_000)?;
            if let Some(lease) = &req.automation_lease {
                let config = nola_types::sha256_hex(format!("{}:{}:{}", req.conversation_id, req.run_id, req.assistant_message_id).as_bytes());
                automation_run::bind(tx, lease, &automation_run::ScheduledTurn {
                    conversation: &req.conversation_id, run: &req.run_id, user_message: &req.user_message_id,
                    assistant_message: &req.assistant_message_id, config_digest: &config,
                })?;
            }
            if let Some(ref reservation) = queued_reservation {
                reservation.commit_in_tx(tx)?;
            }
            if checkpoint {
                if tx.get_kv(&checkpoint_key)?.is_some() {
                    return Err(nola_store::StoreError::Other("conversation_busy".into()));
                }
                tx.set_kv(&checkpoint_key, &json!({
                    "conversation_id": req.conversation_id, "run_id": req.run_id,
                    "assistant_message_id": req.assistant_message_id,
                    "user_message_id": req.user_message_id, "user_seq": user.seq,
                    "host_worker_pid": std::process::id(),
                    "host_worker_birth": crate::daemon::host_worker_birth(std::process::id()),
                    "started_at_ms": created_at_ms, "automation_occurrence_id": automation_occurrence,
                }))?;
            }
            Ok(())
        }) {
            emit_turn_failed(CanonicalError::from(&error), false);
            return;
        }
        turn_guard.automation.clone_from(&automation_occurrence);
        if let Some(reservation) = queued_reservation {
            reservation.finish_tx_commit();
        }
        let _ = ev_tx.send(json!({
            "kind": "user_message_committed", "conversation_id": req.conversation_id, "message_id": req.user_message_id,
        }));
    } else if let Some(reservation) = queued_reservation {
        if let Err(code) = reservation.commit() {
            emit_turn_failed(CanonicalError::from_code(code, code), false);
            return;
        }
    }

    runtime.set_control_state(&req.conversation_id, control_state);
    runtime.begin_turn(&req.conversation_id, req.run_id.clone(), req.route.model.clone(), Arc::clone(&cancel));
    runtime.set_turn_routing(
        &req.conversation_id,
        req.execution_backend.clone(),
        req.route.reasoning_effort.clone(),
        None,
    );
    drop(admission);

    let mut journal = req.publish_live_journal.then(|| LiveJournalPublisher::new(
        json!({
            "conversation_id": req.conversation_id, "run_id": req.run_id,
            "assistant_message_id": req.assistant_message_id,
            "status": "running", "journal_seq": 0, "started_at_ms": now_ms(),
            "automation_occurrence_id": automation_occurrence,
        }),
        "core_embedded".into(), 1, Some(effective_workspace_root.clone()),
    ));

    let input = TurnAttachments::prepare(req.media, &req.attachments, &|mime| nola_llm::takes_media(&req.route, mime), true);
    let effective_prompt = input.render(&req.prompt, reg.get("read_file").map(|_| &mut ctx));
    let engine = crate::turn_context::conversation_engine(store.clone(), Arc::new(reg), caller);
    let run_id_ref = req.run_id.clone();

    let ui_owner = nola_modules::a2ui::UiSurfaceOwner {
        authority_id: ui_authority_id, conversation_id: req.conversation_id.clone(),
        participant_id: "assistant".into(), context_id: "conversation".into(),
        originating_run_id: req.run_id.clone(), message_id: req.assistant_message_id.clone(), part_id: String::new(),
    };
    let ui_surface_prefix = format!(
        "ui_{}",
        req.run_id.trim_start_matches("run-").chars().filter(|c| c.is_ascii_alphanumeric()).take(12).collect::<String>()
    );
    let mut ui_compiler = req.supports_a2ui.then(|| {
        nola_modules::intelligent_ui::StreamingUiCompiler::with_surface_prefix(ui_surface_prefix.clone())
    });
    let mut visible_text_acc = String::new();
    let mut committed_visible_text_len: usize = 0;

    let emit_streaming_ui_output = |out: nola_modules::intelligent_ui::StreamingUiOutput,
                                    visible_text_acc: &mut String,
                                    journal: &mut Option<LiveJournalPublisher>| {
        if !out.visible_text_delta.is_empty() {
            visible_text_acc.push_str(&out.visible_text_delta);
            let filtered = AgentEvent::TextDelta { delta: out.visible_text_delta };
            runtime.apply_event(&req.conversation_id, &filtered);
            if let Some(j) = journal.as_mut() {
                for frame in j.on_agent_event(&store, &filtered) {
                    let _ = ev_tx.send(json!({"kind": "journal_committed", "frame": frame}));
                }
            }
            let _ = ev_tx.send(normalize_agent_event(&filtered, &run_id_ref, req.locale.code()));
        }
        for update in out.updates {
            let result = if update.is_delete {
                nola_modules::a2ui::delete_ui_surface(&store, &req.conversation_id, &update.surface_id)
            } else {
                nola_modules::a2ui::render_ui_surface_for_owner(&store, ui_owner.clone(), &update.spec)
            };
            if let Ok(Some(snapshot)) = result {
                if let Ok(val) = serde_json::to_value(&snapshot) {
                    runtime.record_ui_surface(&req.conversation_id, val.clone());
                    if let Some(j) = journal.as_mut() {
                        for frame in j.publish_ui_surface(&store, &snapshot) {
                            let _ = ev_tx.send(json!({"kind": "journal_committed", "frame": frame}));
                        }
                    }
                    let _ = ev_tx.send(json!({"kind": "ui_surface", "snapshot": val}));
                }
            }
        }
    };

    let result = engine.run_identified(
        &ctx, &effective_prompt, input.media, run_cfg, Some(&run_id_ref),
        |mut agent_ev| {
            if let Some(lease) = &execution { lease.observe(&agent_ev); }
            if runtime.active_run_id(&req.conversation_id).as_deref() != Some(&run_id_ref) {
                cancel.store(true, Ordering::Release);
                return;
            }
            if let Some(compiler) = ui_compiler.as_mut() {
                match &agent_ev {
                    AgentEvent::StreamReset => {
                        *compiler = nola_modules::intelligent_ui::StreamingUiCompiler::with_surface_prefix(ui_surface_prefix.clone());
                        visible_text_acc.truncate(committed_visible_text_len.min(visible_text_acc.len()));
                    }
                    AgentEvent::TextDelta { delta } => {
                        emit_streaming_ui_output(compiler.push_delta(delta), &mut visible_text_acc, &mut journal);
                        return;
                    }
                    AgentEvent::ToolStarted { .. } => {
                        emit_streaming_ui_output(compiler.finish(), &mut visible_text_acc, &mut journal);
                        committed_visible_text_len = visible_text_acc.len();
                    }
                    AgentEvent::TurnCompleted { final_text, .. } => {
                        if visible_text_acc.is_empty() && compiler.surface_count() == 0
                            && compiler.active_surface_id().is_none() && !final_text.is_empty()
                        {
                            emit_streaming_ui_output(compiler.push_delta(final_text), &mut visible_text_acc, &mut journal);
                        }
                        emit_streaming_ui_output(compiler.finish(), &mut visible_text_acc, &mut journal);
                    }
                    _ => {}
                }
                if let AgentEvent::TurnCompleted { final_text, .. } = &mut agent_ev {
                    if compiler.surface_count() > 0 || !visible_text_acc.is_empty() {
                        final_text.clone_from(&visible_text_acc);
                    }
                }
            } else {
                match &agent_ev {
                    AgentEvent::TextDelta { delta } => visible_text_acc.push_str(delta),
                    AgentEvent::StreamReset => visible_text_acc.truncate(committed_visible_text_len.min(visible_text_acc.len())),
                    AgentEvent::ToolStarted { .. } => committed_visible_text_len = visible_text_acc.len(),
                    _ => {}
                }
            }
            runtime.apply_event(&req.conversation_id, &agent_ev);
            if let Some(j) = journal.as_mut() {
                for frame in j.on_agent_event(&store, &agent_ev) {
                    let _ = ev_tx.send(json!({"kind": "journal_committed", "frame": frame}));
                }
            }
            let _ = ev_tx.send(normalize_agent_event(&agent_ev, &run_id_ref, req.locale.code()));
        },
    );

    let result = match execution.map(|lease| lease.finish(&result, req.max_steps)) {
        Some(Err(error)) if result.is_ok() =>
            Err(nola_engine::AgentError::Store(nola_store::StoreError::Other(error))),
        _ => result,
    };
    if let Some(compiler) = ui_compiler.as_mut() {
        emit_streaming_ui_output(compiler.finish(), &mut visible_text_acc, &mut journal);
    }
    planning_state.clear_session(&req.conversation_id);

    let _commit = crate::runtime_state::conversation_commit_guard();
    let emit_cancelled = || {
        let _ = ev_tx.send(json!({
            "kind": "turn_failed", "session_id": req.conversation_id, "run_id": req.run_id,
            "error": "cancelled", "cancelled": true
        }));
    };
    if runtime.active_run_id(&req.conversation_id).as_deref() != Some(&req.run_id) {
        emit_cancelled();
        return;
    }
    let compiled_inline_ui = ui_compiler.as_ref().is_some_and(|c| c.surface_count() > 0);
    let artifact = match &result {
        Ok(res) => {
            let clean = if req.supports_a2ui && (compiled_inline_ui || !visible_text_acc.is_empty()) {
                visible_text_acc.as_str()
            } else {
                res.final_text.as_str()
            };
            runtime.finish_turn_ok(&req.conversation_id, clean, res.usage.clone(), res.cancelled)
        }
        Err(err) => runtime.finish_turn_error_canonical(&req.conversation_id, crate::reasons::told(err, req.locale)),
    };
    let Some(artifact) = artifact else { emit_cancelled(); return };
    let cancelled = artifact.cancelled;
    let media_attachments = {
        let mut collected = Vec::new();
        if let Ok(ref res) = result {
            crate::web_server::chat_sse::collect_image_effect_attachments(&req.conversation_id, &res.effects, &mut collected);
        }
        collected
    };
    let status = match &result {
        Ok(res) => nola_engine::runtime::turn_completion_status(
            cancelled, res.stop_reason.as_deref(), &artifact.text, !artifact.ui_surfaces.is_empty() || !media_attachments.is_empty(),
        ),
        Err(_) if cancelled => "cancelled",
        Err(_) => "failed",
    };
    let reply_progress = artifact.reply_progress.filter(|_| status == "completed");
    if req.persist_user_message {
        let tools: Vec<_> = artifact.tool_calls.iter().map(|t| t.to_legacy_web_json()).collect();
        let model_id = (!req.route.model.trim().is_empty()).then_some(req.route.model.as_str());
        let mut event = json!({
            "id": req.assistant_message_id, "run_id": req.run_id, "role": "assistant",
            "content": artifact.text, "reasoning": artifact.reasoning, "toolCalls": tools,
            "uiSurfaces": artifact.ui_surfaces, "status": status, "cancelled": cancelled,
            "stop_reason": result.as_ref().ok().and_then(|res| res.stop_reason.as_deref()),
            "usage": artifact.usage, "created_at_ms": now_ms(),
        });
        if !media_attachments.is_empty() {
            event["attachments"] = json!(media_attachments);
        }
        crate::turn_context::apply_reply_attribution_fields(
            &mut event, model_id, true, req.execution_backend.as_deref(),
            req.expert_id.as_deref(), req.expert_name.as_deref(),
        );
        if let Some(progress) = reply_progress { event["reply_progress"] = json!(progress); }
        if let Some(error) = &artifact.error { event["error"] = json!(error); }
        if let Err(error) = store.with_write_tx(|tx| {
            if tx.conversation_deleted(&req.conversation_id)? {
                return Err(nola_store::StoreError::Other("conversation_deleted".into()));
            }
            if checkpoint {
                let owner = tx.get_kv(&checkpoint_key)?.unwrap_or_default();
                if owner["run_id"] != req.run_id || owner["assistant_message_id"] != req.assistant_message_id {
                    return Err(nola_store::StoreError::Other("embedded turn changed".into()));
                }
                tx.delete_kv(&checkpoint_key)?;
            }
            tx.append_event(&req.conversation_id, "chat_assistant", event, 50_000)?;
            Ok(())
        }) {
            emit_turn_failed(CanonicalError::from(&error), false);
            return;
        }
        turn_guard.checkpoint_key = None;
    }
    if let Some(j) = journal.as_mut() {
        for frame in j.finish_and_seal(&store, status, &artifact.text, &artifact.reasoning, status == "failed") {
            if frame["type"] == "error" {
                emit_turn_failed(CanonicalError::from_code("storage_error", "storage_error"), false);
                return;
            }
            let _ = ev_tx.send(json!({"kind": "journal_committed", "frame": frame}));
        }
    }
    let terminal = match result {
        Ok(res) => json!({
            "kind": "turn_completed", "session_id": res.session_id, "run_id": req.run_id,
            "steps": res.steps, "final_text": artifact.text, "usage": res.usage, "reply_progress": reply_progress,
            "stop_reason": res.stop_reason, "cancelled": cancelled, "status": status,
        }),
        Err(_) if cancelled => {
            drop(_commit);
            drop(turn_guard);
            emit_cancelled();
            return;
        }
        Err(err) => {
            let canon = crate::reasons::told(&err, req.locale);
            json!({
                "kind": "turn_failed", "session_id": req.conversation_id, "run_id": req.run_id,
                "error": canon.user_message, "canonical_error": canon,
                "error_detail": canon, "cancelled": cancelled,
            })
        }
    };
    // Release CONTROL_COMMITS and the conversation turn slot BEFORE delivering the terminal event
    // so an immediate follow-up queued turn never races into conversation_busy.
    drop(_commit);
    drop(turn_guard);
    let _ = ev_tx.send(terminal);
}

fn retry_event(notice: &nola_llm::RetryNotice, locale: &str) -> Value {
    let mut event = notice.to_event(locale);
    event["kind"] = json!("model_retry");
    event
}

fn normalize_agent_event(ev: &AgentEvent, run_id: &str, locale: &str) -> Value {
    let tool_meta = |name: &str| {
        let meta = tool_presentation_meta(name);
        json!({"display_category": meta.display_category, "is_plumbing": meta.is_plumbing})
    };
    match ev {
        AgentEvent::SessionStarted { session_id, model } => json!({
            "kind": "session_started", "session_id": session_id, "run_id": run_id, "model": model,
        }),
        AgentEvent::TextDelta { delta } => json!({"kind": "text_delta", "delta": delta}),
        AgentEvent::ReasoningDelta { delta } => json!({"kind": "reasoning_delta", "delta": delta}),
        AgentEvent::StreamReset => json!({"kind": "stream_reset"}),
        AgentEvent::HostedToolStarted { name } => json!({"kind": "hosted_tool_started", "name": name}),
        AgentEvent::ModelRetry(notice) => retry_event(notice, locale),
        AgentEvent::ToolStarted { call_id, name, arguments } => json!({
            "kind": "tool_started", "call_id": call_id, "name": name, "arguments": arguments, "meta": tool_meta(name),
        }),
        AgentEvent::ToolFinished { call_id, name, is_error, summary, effects, full_output_ref, cancelled } => {
            let mut event = json!({
                "kind": "tool_finished", "call_id": call_id, "name": name, "is_error": is_error,
                "summary": summary, "effects": effects, "full_output_ref": full_output_ref, "meta": tool_meta(name),
            });
            if *cancelled { event["cancelled"] = json!(true); }
            event
        }
        AgentEvent::Compacted { tokens_before, tokens_after, micro_tools, summary_messages } => json!({
            "kind": "compacted", "tokens_before": tokens_before, "tokens_after": tokens_after,
            "micro_tools": micro_tools, "summary_messages": summary_messages,
        }),
        AgentEvent::TurnCompleted { session_id, steps, usage, final_text, stop_reason, cancelled, status } => json!({
            "kind": "engine_turn_completed", "session_id": session_id, "run_id": run_id, "steps": steps,
            "usage": usage, "final_text": final_text, "stop_reason": stop_reason,
            "cancelled": cancelled, "status": status,
        }),
    }
}

fn serialize_structured_messages_for_local_host(req: &StructuredModelRequest) -> Vec<Value> {
    let mut messages = Vec::new();
    let system_text = req.frozen_system_prefix.iter()
        .map(|b| b.text.as_str()).filter(|s| !s.trim().is_empty()).collect::<Vec<_>>().join("\n\n");
    if !system_text.is_empty() { messages.push(json!({"role": "system", "content": system_text})); }
    for msg in &req.history {
        match msg {
            HistoryMessage::User { content, media } if media.is_empty() => {
                messages.push(json!({"role": "user", "content": content}));
            }
            HistoryMessage::User { content, media } => {
                let mut parts = Vec::new();
                if !content.is_empty() { parts.push(json!({"type": "text", "text": content})); }
                for att in media {
                    parts.push(json!({
                        "type": "image_url",
                        "image_url": {"url": format!("data:{};base64,{}", att.mime_type, att.bytes_base64)}
                    }));
                }
                messages.push(json!({"role": "user", "content": parts}));
            }
            HistoryMessage::Assistant { content, reasoning, tool_calls, .. } => {
                let mut m = json!({"role": "assistant", "content": content});
                if let Some(r) = reasoning { m["reasoning"] = Value::String(r.clone()); }
                if !tool_calls.is_empty() {
                    m["tool_calls"] = Value::Array(tool_calls.iter().map(|tc| json!({
                        "id": tc.call_id, "type": "function",
                        "function": {
                            "name": tc.name,
                            "arguments": serde_json::to_string(&tc.arguments).unwrap_or_else(|_| "{}".into()),
                        }
                    })).collect());
                }
                messages.push(m);
            }
            HistoryMessage::Tool { call_id, tool_name, payload, .. } => {
                messages.push(json!({
                    "role": "tool", "tool_call_id": call_id, "name": tool_name, "content": payload.to_model_string(),
                }));
            }
        }
    }
    let reminder_text = req.ephemeral_tail_reminders.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join("\n");
    if !reminder_text.trim().is_empty() {
        messages.push(json!({"role": "user", "content": reminder_text}));
    }
    messages
}

fn parse_local_tool_calls(raw: Option<&Value>) -> Vec<ModelToolCall> {
    raw.and_then(Value::as_array).into_iter().flatten().enumerate().filter_map(|(idx, tc)| {
        let func = tc.get("function").and_then(Value::as_object);
        let name = func.and_then(|f| f.get("name")).or_else(|| tc.get("name"))
            .and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())?.to_string();
        let call_id = tc.str_non_empty(&["call_id", "id"]).map(ToString::to_string)
            .unwrap_or_else(|| format!("local_call_{idx}"));
        let arguments = match func.and_then(|f| f.get("arguments")).or_else(|| tc.get("arguments")) {
            Some(Value::String(s)) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({})),
            Some(v @ Value::Object(_)) => v.clone(),
            _ => json!({}),
        };
        Some(ModelToolCall { call_id, name, arguments })
    }).collect()
}

fn parse_token_usage(raw: Option<&Value>) -> TokenUsage {
    let Some(obj) = raw.and_then(Value::as_object) else { return TokenUsage::default() };
    let input_tokens = obj.u64_any(&["input_tokens", "prompt_tokens"]).unwrap_or(0);
    let output_tokens = obj.u64_any(&["output_tokens", "completion_tokens"]).unwrap_or(0);
    TokenUsage {
        input_tokens, output_tokens,
        cache_read_tokens: obj.u64_any(&["cache_read_tokens"]).unwrap_or(0),
        cache_write_tokens: obj.u64_any(&["cache_write_tokens"]).unwrap_or(0),
        reasoning_tokens: obj.u64_any(&["reasoning_tokens"]).unwrap_or(0),
        usage_reported: input_tokens > 0 || output_tokens > 0,
    }
}

fn parse_approval_reply(reply: &Value) -> Option<ApprovalResolution> {
    let approved = match reply.get("approved") {
        Some(v) => Some(v.as_bool()?),
        None => None,
    };
    let decision = match reply.get("decision") {
        None if approved? => ApprovalResolution::AllowOnce,
        None => ApprovalResolution::Deny,
        Some(v) => match v.as_str()?.trim().to_ascii_lowercase().as_str() {
            "allow_once" | "allow" | "approve" | "approved" | "yes" | "true" => ApprovalResolution::AllowOnce,
            "allow_conversation" | "allow_session" => ApprovalResolution::AllowSession,
            "allow_always" => ApprovalResolution::AllowAlways,
            "deny" | "reject" | "no" | "false" => ApprovalResolution::Deny,
            _ => return None,
        },
    };
    approved.is_none_or(|v| v == decision.is_allowed()).then_some(decision)
}
