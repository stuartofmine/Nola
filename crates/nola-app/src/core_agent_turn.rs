// SPDX-License-Identifier: Apache-2.0
//! Unified Core-owned `AgentEngine` multi-step turn pump for FFI (Apple) and JNI (Android).
//!
//! Runs the authoritative `nola_engine::AgentEngine` (frozen system prefix, KV-stable
//! tool catalog, parallel read-only tools, compaction + loop breaker, loop guard,
//! reactive HTTP 400 vision downgrade, `EffectivePolicy`, `LiveJournalPublisher`, and
//! SQLite session persistence) inside Rust Core on every platform.
//!
//! Platform clients stay ultra-thin and only service 3 optional host callbacks when needed:
//! 1. `local_model_request` — ONLY for on-device inference (Apple MLX / Android llama.cpp).
//!    Remote models run 100% natively inside Rust `nola-llm` with zero client round-trips.
//! 2. `device_tool_request` — ONLY for OS-native device tools (Calendar, Reminders,
//!    Contacts, Location, Clipboard, Photo Picker). `web_fetch`, `web_search`, `memory_*`,
//!    `skill_*`, `tool_output`, `tool_search`, and planning tools run natively in Rust.
//! 3. `approval_request` / `user_question` — native OS permission & question sheets.

use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use crate::json_args::JsonValueExt;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use nola_engine::{
    register_planning_tools, AgentEngine, AgentEvent, AgentRunConfig, ApprovalCallback,
    EffectivePolicy, ForceToolSet, HookRunner, HttpModelCaller, ModelCaller, PlanningState,
    UserInputCallback,
};
use nola_engine::runtime::ApprovalResolution;
use nola_llm::{CallParams, LlmError};
use nola_modules::ModulesSuite;
use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, tool_presentation_meta, CanonicalError, CapabilityDomain, FrozenSystemBlock,
    GenerationParams, HistoryMessage, HostCapabilities, MediaAttachment, ModelCapabilities,
    ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta, ModelToolCall,
    NormalizedModelResponse, PermissionProfile, StructuredModelRequest, TokenUsage,
    ToolExecutionResult, ToolSpec, ToolTier,
};
use serde_json::{json, Value};

use crate::core_llm_bridge::{make_attachment, parse_tool_schema};
use crate::daemon::live_journal::LiveJournalPublisher;

/// Desktop-only built-in tools disabled automatically when `mobile_safe_builtins: true`.
const DESKTOP_ONLY_BUILTIN_TOOLS: &[&str] = &[
    "bash",
    "pty_exec",
    "browser",
    "computer",
    "lsp",
    "lsp_diagnostics",
    "git",
    "code_exec",
    "workspace_checkpoint",
];

/// Opaque handle for an active Core-owned `AgentEngine` turn pump.
pub struct CoreAgentTurnPump {
    rx: mpsc::Receiver<Value>,
    store: Store,
    workspace_root: PathBuf,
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
        let parsed = parse_turn_request(&store, req_json)?;
        let cancel = Arc::new(AtomicBool::new(false));
        let pending: Arc<Mutex<BTreeMap<String, mpsc::Sender<Value>>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let next_req = Arc::new(AtomicU64::new(1));
        let (ev_tx, ev_rx) = mpsc::channel::<Value>();

        let conversation_id = parsed.conversation_id.clone();
        let run_id = parsed.run_id.clone();
        let pump_store = store.clone();
        let pump_workspace_root = workspace_root.clone();
        let approval_prefix = format!("approval-{}-", new_id());
        let worker_prefix = approval_prefix.clone();
        let worker_cancel = Arc::clone(&cancel);
        let worker_pending = Arc::clone(&pending);
        let worker_name = format!(
            "nola-agent-turn-{}",
            &parsed.run_id[..parsed.run_id.len().min(8)]
        );

        let worker = std::thread::Builder::new()
            .name(worker_name)
            .spawn(move || {
                run_agent_turn_worker(
                    store,
                    suite,
                    workspace_root,
                    parsed,
                    worker_cancel,
                    worker_pending,
                    next_req,
                    worker_prefix,
                    ev_tx,
                );
            })
            .map_err(|e| format!("failed to spawn Core agent turn worker: {e}"))?;

        Ok(Self {
            rx: ev_rx,
            store: pump_store,
            workspace_root: pump_workspace_root,
            conversation_id,
            run_id,
            approval_prefix,
            cancel,
            pending,
            worker: Some(worker),
        })
    }

    /// Poll the next normalized event or host callback request, blocking up to `wait_ms`.
    pub fn poll(&self, wait_ms: u32) -> Value {
        let timeout = Duration::from_millis(u64::from(wait_ms).min(30_000));
        match self.rx.recv_timeout(timeout) {
            Ok(ev) => {
                // An earlier session grant may already have released a queued sibling.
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
        let request_id = payload.str_non_empty(&["request_id"]);
        let Some(req_id) = request_id else {
            return json!({"ok": false, "error": "missing request_id"});
        };
        if self.cancel.load(Ordering::Acquire)
            || payload.get("conversation_id").is_some_and(|id| id != &self.conversation_id)
        {
            return json!({"ok": false, "error": "inactive_request_owner"});
        }
        if req_id.starts_with(&self.approval_prefix) {
            let Some(decision) = parse_approval_reply(payload) else {
                return json!({"ok": false, "error": "invalid_permission_decision"});
            };
            let interactions = crate::shared_conversation_runtime().interactions();
            let pending_info = if matches!(
                decision,
                ApprovalResolution::AllowSession | ApprovalResolution::AllowAlways
            ) {
                interactions.peek_approval_with_reason(&self.conversation_id, req_id)
            } else {
                None
            };
            let resolved = interactions.resolve_approval(&self.conversation_id, req_id, decision);
            if resolved {
                if let Some((tool_name, args, reason, true)) = pending_info {
                    let ws = self
                        .store
                        .get_session(&self.conversation_id)
                        .ok()
                        .flatten()
                        .map(|s| PathBuf::from(&s.workspace_root))
                        .filter(|p| p.is_dir())
                        .unwrap_or_else(|| self.workspace_root.clone());
                    if decision == ApprovalResolution::AllowAlways {
                        let active_profile = crate::web_api::effective_conversation_permission_profile(
                            &self.store,
                            &self.conversation_id,
                        );
                        crate::web_api::persist_always_allow_rule_with_context(
                            &self.store,
                            &ws,
                            &tool_name,
                            &args,
                            &reason,
                            active_profile,
                        );
                    }
                    let _ = nola_engine::policy::persist_session_target_approval(
                        &self.store,
                        &self.conversation_id,
                        &ws,
                        &tool_name,
                        &args,
                    );
                }
            }
            return json!({"ok": resolved, "request_id": req_id});
        }
        let sender = self
            .pending
            .lock()
            .ok()
            .and_then(|map| map.get(req_id).cloned());
        let Some(tx) = sender else {
            return json!({
                "ok": false,
                "error": format!("no pending host request for request_id '{req_id}'")
            });
        };
        match tx.send(payload.clone()) {
            Ok(()) => json!({"ok": true, "request_id": req_id}),
            Err(_) => json!({
                "ok": false,
                "error": format!("host request '{req_id}' is no longer waiting")
            }),
        }
    }

    /// Cooperatively cancel the running turn and wake any blocked host callback.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        crate::shared_conversation_runtime()
            .interactions()
            .cancel_conversation_for_run(&self.conversation_id, Some(&self.run_id), false);
        if let Ok(mut map) = self.pending.lock() {
            map.clear();
        }
    }
}

impl Drop for CoreAgentTurnPump {
    fn drop(&mut self) {
        self.cancel();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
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
        let seq = self.next_req.fetch_add(1, Ordering::AcqRel);
        let req_id = format!("req-{seq}-{}", new_id());
        let (tx, rx) = mpsc::channel::<Value>();
        if let Ok(mut map) = self.pending.lock() {
            map.insert(req_id.clone(), tx);
        }
        (req_id, rx)
    }

    fn unregister(&self, req_id: &str) {
        if let Ok(mut map) = self.pending.lock() {
            map.remove(req_id);
        }
    }

    fn request_once(&self, mut event: Value, timeout: Duration) -> Result<Value, String> {
        if self.cancel.load(Ordering::Acquire) {
            return Err("cancelled".into());
        }
        let (req_id, rx) = self.register();
        if let Some(obj) = event.as_object_mut() {
            obj.insert("request_id".into(), Value::String(req_id.clone()));
        }
        if self.ev_tx.send(event).is_err() {
            self.unregister(&req_id);
            return Err("event receiver disconnected".into());
        }
        let deadline = Instant::now() + timeout;
        let result = loop {
            if self.cancel.load(Ordering::Acquire) {
                break Err("cancelled".into());
            }
            if Instant::now() >= deadline {
                break Err("host callback timed out".into());
            }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(val) => break Ok(val),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    break Err("host callback cancelled or disconnected".into());
                }
            }
        };
        self.unregister(&req_id);
        result
    }
}

/// `ModelCaller` that bridges on-device inference (Apple MLX / Android llama.cpp)
/// through the bidirectional `local_model_request` host callback while keeping
/// the full `AgentEngine` loop, compaction, tools, and persistence inside Rust Core.
struct LocalHostModelCaller {
    bridge: HostCallbackBridge,
    timeout: Duration,
}

impl ModelCaller for LocalHostModelCaller {
    fn discloses_externally(&self, _route: &ModelRouteConfig) -> bool {
        false
    }

    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let params = CallParams::default();
        self.call_cancellable(route, req, &params, stream, on_delta)
    }

    fn call_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        call_params: &CallParams,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        let is_cancelled = || {
            self.bridge.cancel.load(Ordering::Acquire)
                || call_params
                    .cancel
                    .as_ref()
                    .is_some_and(|c| c.load(Ordering::Acquire))
        };
        if is_cancelled() {
            return Err(LlmError::Cancelled);
        }

        let (req_id, rx) = self.bridge.register();
        let system_prompt = req
            .frozen_system_prefix
            .iter()
            .map(|b| b.text.as_str())
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n\n");
        let messages = serialize_structured_messages_for_local_host(req);
        let tools: Vec<Value> = req
            .prefix_stable_tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters
                    }
                })
            })
            .collect();

        let event = json!({
            "kind": "local_model_request",
            "request_id": req_id,
            "model": route.model,
            "stream": stream,
            "system_prompt": system_prompt,
            "messages": messages,
            "tools": tools,
            "max_output_tokens": req.max_output_tokens,
            "temperature": route.temperature,
            "top_p": route.top_p,
            "top_k": call_params.generation.top_k,
            "seed": call_params.generation.seed,
            "stop": call_params.generation.stop,
            "json_schema": req.json_schema,
        });
        if self.bridge.ev_tx.send(event).is_err() {
            self.bridge.unregister(&req_id);
            return Err(LlmError::Cancelled);
        }

        let deadline = Instant::now() + self.timeout;
        let mut accumulated_text = String::new();
        let mut accumulated_reasoning = String::new();
        let mut tool_call_filter = nola_llm::adapter::InlineToolCallStreamFilter::new();

        let outcome = loop {
            if is_cancelled() {
                break Err(LlmError::Cancelled);
            }
            if Instant::now() >= deadline {
                break Err(LlmError::Http(
                    "on-device local_model_request timed out".into(),
                ));
            }
            match rx.recv_timeout(Duration::from_millis(40)) {
                Ok(msg) => {
                    let kind = msg.str_or(&["kind"], "completed");
                    match kind {
                        "text_delta" => {
                            if let Some(delta) = msg.str_any(&["delta"]) {
                                if !delta.is_empty() {
                                    accumulated_text.push_str(delta);
                                    for seg in tool_call_filter.push_segments(delta) {
                                        match seg {
                                            nola_llm::adapter::InlineStreamSegment::Text(t)
                                                if !t.is_empty() =>
                                            {
                                                on_delta(ModelStreamDelta::Text(t));
                                            }
                                            nola_llm::adapter::InlineStreamSegment::Reasoning(r)
                                                if !r.is_empty() =>
                                            {
                                                on_delta(ModelStreamDelta::Reasoning(r));
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                        }
                        "reasoning_delta" => {
                            if let Some(delta) = msg.str_any(&["delta"]) {
                                if !delta.is_empty() {
                                    accumulated_reasoning.push_str(delta);
                                    on_delta(ModelStreamDelta::Reasoning(delta.to_string()));
                                }
                            }
                        }
                        "error" => {
                            let err_text = msg.str_or(&["error"], "local model failed");
                            if msg.bool_any(&["cancelled"])
                                .unwrap_or(false)
                            {
                                break Err(LlmError::Cancelled);
                            }
                            break Err(LlmError::Http(err_text.to_string()));
                        }
                        "completed" | _ => {
                            let content = msg.str_any(&["content"])
                                .map(ToString::to_string)
                                .unwrap_or_else(|| accumulated_text.clone());
                            let reasoning = msg.str_any(&["reasoning"])
                                .filter(|s| !s.is_empty())
                                .map(ToString::to_string)
                                .or_else(|| {
                                    if accumulated_reasoning.is_empty() {
                                        None
                                    } else {
                                        Some(accumulated_reasoning.clone())
                                    }
                                });
                            let tool_calls = parse_local_tool_calls(msg.get("tool_calls"));
                            let stop_reason = match msg.str_or(&["stop_reason"], "")
                            {
                                "tool_calls" | "tool_use" => ModelStopReason::ToolCalls,
                                "output_limit" | "max_tokens" | "length" => {
                                    ModelStopReason::OutputLimit
                                }
                                "content_filter" => ModelStopReason::ContentFilter,
                                _ if !tool_calls.is_empty() => ModelStopReason::ToolCalls,
                                _ => ModelStopReason::Stop,
                            };
                            for seg in tool_call_filter.finish_segments() {
                                match seg {
                                    nola_llm::adapter::InlineStreamSegment::Text(t)
                                        if !t.is_empty() =>
                                    {
                                        on_delta(ModelStreamDelta::Text(t));
                                    }
                                    nola_llm::adapter::InlineStreamSegment::Reasoning(r)
                                        if !r.is_empty() =>
                                    {
                                        on_delta(ModelStreamDelta::Reasoning(r));
                                    }
                                    _ => {}
                                }
                            }
                            let usage = parse_token_usage(msg.get("usage"));
                            break Ok(nola_llm::adapter::finalize_response(
                                msg.str_any(&["response_id"]).map(ToString::to_string),
                                Some(route.model.clone()),
                                content,
                                reasoning,
                                tool_calls,
                                stop_reason,
                                usage,
                                None,
                            ));
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break Err(LlmError::Cancelled),
            }
        };

        self.bridge.unregister(&req_id);
        outcome
    }
}

/// Proxy `ToolHandler` for OS-native device tools (Calendar, Reminders, Location,
/// Contacts, Clipboard, Photo Picker) executed by the mobile/desktop host shell.
struct DeviceProxyToolHandler {
    spec: ToolSpec,
    bridge: HostCallbackBridge,
    timeout: Duration,
}

impl ToolHandler for DeviceProxyToolHandler {
    fn spec(&self) -> ToolSpec {
        self.spec.clone()
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let req_ev = json!({
            "kind": "device_tool_request",
            "tool_name": self.spec.schema.name,
            "arguments": args,
            "read_only": self.spec.read_only,
        });
        match self.bridge.request_once(req_ev, self.timeout) {
            Ok(reply) => {
                let is_error = reply.bool_any(&["is_error"])
                    .unwrap_or(false);
                let media = parse_media_array(reply.get("media"));
                if is_error {
                    let code = reply.str_any(&["error_code"])
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or("device_tool_failed");
                    let msg = reply.str_or(&["error", "output"], "device tool execution failed");
                    return ToolExecutionResult::err_structured(code, msg, None).with_media(media);
                }
                match reply.get("output") {
                    Some(Value::String(text)) => {
                        ToolExecutionResult::ok_text(text.clone()).with_media(media)
                    }
                    Some(other) if !other.is_null() => {
                        let summary = reply.str_any(&["summary"])
                            .map(ToString::to_string)
                            .unwrap_or_else(|| {
                                serde_json::to_string(other).unwrap_or_else(|_| "{}".into())
                            });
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
    run_id: String,
    user_message_id: String,
    assistant_message_id: String,
    persist_user_message: bool,
    attachment_caption: Option<(String, String)>,
    attachments: Vec<Value>,
    is_edited_resend: bool,
    plan_mode: Option<bool>,
    resume: bool,
    prompt: String,
    media: Vec<MediaAttachment>,
    frozen_system_blocks: Vec<FrozenSystemBlock>,
    is_local_host_model: bool,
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
    enable_approval_callback: bool,
    enable_user_input_callback: bool,
    network_allowed: bool,
    enable_local_dev_tools: bool,
    json_schema: Option<Value>,
    execution_backend: Option<String>,
    expert_id: Option<String>,
    expert_name: Option<String>,
}

fn parse_turn_request(store: &Store, req: &Value) -> Result<ParsedTurnRequest, String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "Core agent turn request must be a JSON object".to_string())?;
    let media = parse_media_array(obj.get("media"));
    let attachments = obj
        .arr_any(&["attachments"])
        .cloned()
        .unwrap_or_default();
    let prompt = obj
        .str_any(&["prompt", "user_message"])
        .map(ToString::to_string)
        .unwrap_or_default();
    if prompt.trim().is_empty() && media.is_empty() && attachments.is_empty() {
        return Err("missing non-empty 'prompt'".to_string());
    }

    let conversation_id = obj.str_non_empty(&["conversation_id", "session_id"])
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let run_id = obj.str_non_empty(&["run_id"])
        .map(ToString::to_string)
        .unwrap_or_else(new_id);
    let user_message_id = obj.str_non_empty(&["user_message_id"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("{run_id}:user"));
    let assistant_message_id = obj.str_non_empty(&["assistant_message_id"])
        .map(ToString::to_string)
        .unwrap_or_else(|| format!("{run_id}:assistant"));

    let is_edited_resend = obj
        .bool_any(&["is_edited_resend", "isEditedResend"])
        .unwrap_or(false);
    let plan_mode = obj.bool_any(&["plan_mode", "planMode"]);
    let resume = obj.bool_any(&["resume"]).unwrap_or(!is_edited_resend);

    let mut frozen_system_blocks = Vec::new();
    if let Some(sys) = obj.str_any(&["system_prompt"])
        .filter(|s| !s.trim().is_empty())
    {
        frozen_system_blocks.push(FrozenSystemBlock {
            id: "system_prompt".into(),
            text: sys.to_string(),
        });
    }
    if let Some(blocks) = obj.arr_any(&["system_blocks"]) {
        for (idx, block) in blocks.iter().enumerate() {
            if let Some(text) = block.str_any(&["text"])
                .filter(|s| !s.trim().is_empty())
            {
                let id = block.str_any(&["id"])
                    .filter(|s| !s.trim().is_empty())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| format!("block_{idx}"));
                frozen_system_blocks.push(FrozenSystemBlock {
                    id,
                    text: text.to_string(),
                });
            }
        }
    }
    if frozen_system_blocks.is_empty() {
        frozen_system_blocks.push(FrozenSystemBlock {
            id: "nola_default".into(),
            text: "You are Nola, a helpful, concise, and accurate AI assistant.".into(),
        });
    }
    let supports_visual_diagrams = obj.bool_any(&["supports_visual_diagrams"]).unwrap_or(true);
    if supports_visual_diagrams
        && !frozen_system_blocks
            .iter()
            .any(|b| b.text.contains("Visual diagrams (priority:"))
    {
        frozen_system_blocks.push(FrozenSystemBlock {
            id: "nola_visual_guidance".into(),
            text: crate::config::VISUAL_DIAGRAM_GUIDANCE.trim_end().to_string(),
        });
    }

    let (is_local_host_model, route) = parse_route_config(store, obj.get("route"))?;
    let generation = obj
        .get("generation")
        .and_then(|v| serde_json::from_value::<GenerationParams>(v.clone()).ok())
        .unwrap_or_default();

    let mut device_tools = Vec::new();
    if let Some(tools) = obj.arr_any(&["device_tools"]) {
        for raw in tools {
            if let Some(schema) = parse_tool_schema(raw) {
                let read_only = raw.bool_any(&["read_only"])
                    .unwrap_or(false);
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
                device_tools.push(ToolSpec {
                    schema,
                    tier,
                    domain,
                    read_only,
                });
            }
        }
    }

    let disable_builtin_tools = obj.arr_any(&["disable_builtin_tools"])
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();

    let mobile_safe_builtins = obj.bool_any(&["mobile_safe_builtins"])
        .unwrap_or(false);

    let cfg = crate::config::load_active_config(store);
    let mut explicit_permission_override = None;
    for key in ["permission_profile", "permissionProfile"] {
        if let Some(raw) = obj.get(key) {
            let profile = PermissionProfile::parse_strict(
                raw.as_str().ok_or("permission profile must be a string")?,
            )?;
            if explicit_permission_override.is_some_and(|p| p != profile) {
                return Err("conflicting permission profiles".into());
            }
            explicit_permission_override = Some(profile);
        }
    }
    let explicit_auto_recall = obj.bool_any(&["auto_recall_memory"]);
    let turn_policy = crate::turn_context::resolve_turn_policy(
        store,
        &cfg,
        Some(&conversation_id),
        explicit_auto_recall,
        explicit_permission_override,
    );
    let permission_profile = turn_policy.effective_permission_profile;

    let max_steps = obj.u64_any(&["max_steps"])
        .map(|n| n as usize)
        .unwrap_or(24);
    let stream = obj.bool_any(&["stream"]).unwrap_or(true);
    let timeout_secs = obj.u64_any(&["timeout_secs"])
        .unwrap_or(180)
        .clamp(10, 900);
    let auto_recall_memory = turn_policy.auto_recall_memory;
    let publish_live_journal = obj.bool_any(&["publish_live_journal"])
        .unwrap_or(true);
    let persist_user_message = obj.bool_any(&["persist_user_message"])
        .unwrap_or(publish_live_journal);
    let enable_approval_callback = obj.bool_any(&["enable_approval_callback"])
        .unwrap_or(true);
    let enable_user_input_callback = obj.bool_any(&["enable_user_input_callback"])
        .unwrap_or(true);
    let req_network_allowed = obj.bool_any(&["network_allowed"]).unwrap_or(true);
    let network_allowed = turn_policy.network_allowed && req_network_allowed;
    let enable_local_dev_tools = turn_policy.enable_local_dev_tools;
    let json_schema = obj.get("json_schema").cloned().filter(|v| !v.is_null());
    let execution_backend = obj
        .str_non_empty(&["execution_backend", "executionBackend"])
        .map(ToString::to_string);
    let expert_id = obj
        .str_non_empty(&["expert_id", "expertId"])
        .map(ToString::to_string);
    let expert_name = obj
        .str_non_empty(&["expert_name", "expertName"])
        .map(ToString::to_string);

    Ok(ParsedTurnRequest {
        conversation_id,
        run_id,
        user_message_id,
        assistant_message_id,
        persist_user_message,
        attachment_caption: obj.str_any(&["user_content_json"]).and_then(|raw| {
            let meta = serde_json::from_str::<Value>(raw).ok()?;
            let payload = meta["nola.attachments"].as_str().filter(|s| !s.is_empty())?;
            let caption = meta.str_any(&["displayText", "nola.displayMessage"])?;
            Some((caption.to_owned(), payload.to_owned()))
        }),
        attachments,
        is_edited_resend,
        plan_mode,
        resume,
        prompt,
        media,
        frozen_system_blocks,
        is_local_host_model,
        route,
        generation,
        device_tools,
        disable_builtin_tools,
        mobile_safe_builtins,
        permission_profile,
        turn_policy,
        max_steps,
        stream,
        timeout_secs,
        auto_recall_memory,
        publish_live_journal,
        enable_approval_callback,
        enable_user_input_callback,
        network_allowed,
        enable_local_dev_tools,
        json_schema,
        execution_backend,
        expert_id,
        expert_name,
    })
}

fn parse_route_config(
    store: &Store,
    raw_route: Option<&Value>,
) -> Result<(bool, ModelRouteConfig), String> {
    let Some(obj) = raw_route.and_then(|v| v.as_object()) else {
        let active_cfg = crate::config::load_active_config(store);
        let route = crate::config::resolve_model_route(&active_cfg)
            .map_err(|e| format!("no route supplied and active config route unavailable: {e}"))?;
        return Ok((false, route));
    };

    let mode = obj.str_any(&["mode"])
        .map(str::trim)
        .unwrap_or("");
    let endpoint = obj.str_any(&["endpoint", "base_url"])
        .map(str::trim)
        .unwrap_or("");
    let is_local_host = mode.eq_ignore_ascii_case("local_host")
        || mode.eq_ignore_ascii_case("local")
        || (mode.is_empty() && endpoint.is_empty());

    let model = obj.str_non_empty(&["model"])
        .unwrap_or(if is_local_host { "local-device" } else { "" })
        .to_string();
    if model.is_empty() {
        return Err("missing non-empty 'route.model'".into());
    }
    if crate::model_control::chatgpt_plan::is_plan_reference(endpoint)
        || crate::model_control::chatgpt_plan::is_plan_reference(&model)
    {
        let source = if crate::model_control::chatgpt_plan::is_plan_reference(endpoint) {
            endpoint.to_string()
        } else {
            model
                .split_once('/')
                .map(|(prefix, _)| prefix.to_string())
                .unwrap_or_default()
        };
        let route = crate::model_control::chatgpt_plan::route(store, &source, &model)
            .map_err(|e| format!("chatgpt_plan route unavailable: {e}"))?;
        return Ok((false, route));
    }
    if !is_local_host && endpoint.is_empty() {
        return Err("missing non-empty 'route.endpoint' for remote route".into());
    }

    let protocol_str = obj.str_or(&["protocol", "wire_protocol"], "openai_chat");
    let protocol = ModelProtocol::parse(protocol_str)
        .ok_or_else(|| format!("unsupported wire protocol '{protocol_str}'"))?;

    let explicit_caps: Option<ModelCapabilities> = obj
        .get("capabilities")
        .or_else(|| obj.get("execution_capabilities"))
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    let mut capabilities = explicit_caps.clone().unwrap_or_default();
    let temperature = obj.get("temperature").and_then(|v| v.as_f64());
    let top_p = obj
        .get("top_p")
        .or_else(|| obj.get("topP"))
        .and_then(|v| v.as_f64());
    let top_k = obj.u64_any(&["top_k", "topK"])
        .filter(|&n| n >= 1)
        .and_then(|n| u32::try_from(n).ok());
    capabilities.sampling_parameters = crate::model_catalog::resolve_sampling_parameters_capability(
        explicit_caps.as_ref(),
        if is_local_host { "" } else { endpoint },
        &model,
        temperature.is_some() || top_p.is_some() || top_k.is_some(),
        !is_local_host,
    );

    let resolved_ctx = crate::model_catalog::resolve_model_context_window(
        obj.u64_any(&["context_window"])
            .map(|n| n as usize),
        if is_local_host { "" } else { endpoint },
        &model,
        !is_local_host,
    );
    let route = ModelRouteConfig {
        connection_id: obj.str_any(&["connection_id"])
            .unwrap_or(if is_local_host {
                "local_host"
            } else {
                "core_agent_turn"
            })
            .to_string(),
        protocol,
        endpoint: if is_local_host {
            "local://on-device".into()
        } else {
            endpoint.to_string()
        },
        api_key: obj.str_or(&["api_key"], "")
            .to_string(),
        model,
        context_window: resolved_ctx,
        compact_threshold_tokens: obj.u64_any(&["compact_threshold_tokens", "compactThresholdTokens", "auto_compact_threshold_tokens"])
            .map(|n| n as usize)
            .filter(|&n| n >= 1_024),
        max_output_tokens: obj.u64_any(&["max_output_tokens", "max_completion_tokens"])
            .map(|n| n as usize)
            .filter(|&n| n > 0),
        temperature,
        top_p,
        top_k,
        reasoning_effort: obj.str_non_empty(&["reasoning_effort"])
            .map(ToString::to_string),
        prompt_cache_key: obj.str_non_empty(&["prompt_cache_key"])
            .map(ToString::to_string)
            .or_else(|| {
                let conn = obj.str_non_empty(&["connection_id"]).unwrap_or(if is_local_host {
                    "local_host"
                } else {
                    "core"
                });
                Some(format!("nola-v2-{conn}"))
            }),
        capabilities,
    };

    Ok((is_local_host, route))
}

#[allow(clippy::too_many_arguments)]
fn run_agent_turn_worker(
    store: Store,
    suite: Arc<ModulesSuite>,
    workspace_root: PathBuf,
    req: ParsedTurnRequest,
    cancel: Arc<AtomicBool>,
    pending: Arc<Mutex<BTreeMap<String, mpsc::Sender<Value>>>>,
    next_req: Arc<AtomicU64>,
    approval_prefix: String,
    ev_tx: mpsc::Sender<Value>,
) {
    let bridge = HostCallbackBridge {
        ev_tx: ev_tx.clone(),
        pending,
        next_req,
        cancel: Arc::clone(&cancel),
    };

    let caller: Arc<dyn ModelCaller> = if req.is_local_host_model {
        Arc::new(LocalHostModelCaller {
            bridge: bridge.clone(),
            timeout: Duration::from_secs(req.timeout_secs),
        })
    } else {
        match HttpModelCaller::new(req.timeout_secs) {
            Ok(http_caller) => Arc::new(http_caller.with_generation(req.generation.clone())),
            Err(e) => {
                let canon = CanonicalError::from(&e);
                let _ = ev_tx.send(json!({
                    "kind": "turn_failed",
                    "error": e.user_friendly_message(),
                    "canonical_error": canon,
                    "error_detail": canon,
                    "cancelled": false,
                }));
                return;
            }
        }
    };

    let mut reg = ToolRegistry::with_builtin_tools();
    suite.register_tools(&mut reg);
    crate::orchestrator::tools::register_orchestration_tools(&mut reg, store.clone());

    let planning_state = Arc::new(PlanningState::default());
    register_planning_tools(store.clone(), &planning_state, &mut reg);

    if req.enable_user_input_callback {
        let bridge_ui = bridge.clone();
        let cb: UserInputCallback = Arc::new(move |question: &str, options: &[String]| {
            let ev = json!({
                "kind": "user_question",
                "question": question,
                "options": options,
            });
            match bridge_ui.request_once(ev, Duration::from_secs(300)) {
                Ok(reply) => {
                    if reply.bool_any(&["cancelled"])
                        .unwrap_or(false)
                    {
                        return None;
                    }
                    reply.str_any(&["answer", "response"])
                        .map(ToString::to_string)
                }
                Err(_) => None,
            }
        });
        planning_state.set_user_input_callback_for_session(&req.conversation_id, Some(cb));
    }

    if req.mobile_safe_builtins {
        for name in DESKTOP_ONLY_BUILTIN_TOOLS {
            reg.unregister(name);
        }
    }
    for name in &req.disable_builtin_tools {
        reg.unregister(name);
    }

    for spec in &req.device_tools {
        reg.register(Arc::new(DeviceProxyToolHandler {
            spec: spec.clone(),
            bridge: bridge.clone(),
            timeout: Duration::from_secs(req.timeout_secs),
        }));
    }

    let control = crate::runtime_state::load_conversation_control_state(&store, &req.conversation_id);
    nola_modules::custom_tools::apply_active_toolsets(&store, &mut reg, &control.active_toolset_ids);

    let approval_cb: Option<ApprovalCallback> = if req.enable_approval_callback {
        let hub = crate::shared_conversation_runtime().interactions();
        let owner = req.conversation_id.clone();
        let run = req.run_id.clone();
        let workspace = workspace_root.clone();
        let approval_store = store.clone();
        let events = ev_tx.clone();
        let stopped = cancel.clone();
        // Pair FIFO admission with native publication, never hold this lock while waiting.
        let admission = Mutex::new(());
        Some(Arc::new(move |spec: &ToolSpec, args: &Value, reason: &str| {
            let name = &spec.schema.name;
            let profile = crate::web_api::effective_conversation_permission_profile(
                &approval_store,
                &owner,
            );
            let meta = nola_engine::classify_approval_metadata_for_profile(name, args, reason, profile);
            let target = nola_engine::approval_target_key_for_workspace(name, args, &workspace);
            let request = format!("{approval_prefix}{}", new_id());
            let expires = now_ms() + 300_000;
            let rx = {
                let _guard = admission.lock().unwrap();
                if stopped.load(Ordering::Acquire) {
                    return false;
                }
                if meta.allow_session_grant && hub.has_session_grant(&owner, name, &target) {
                    return true;
                }
                let rx = hub.register_approval_for_run_with_profile(
                    request.clone(), owner.clone(), Some(run.clone()), name.clone(),
                    target.clone(), reason.to_owned(), args.clone(), expires, profile,
                );
                // A parallel approval can land between lookup and registration.
                if meta.allow_session_grant && hub.has_session_grant(&owner, name, &target) {
                    hub.remove_interaction(&owner, &request);
                    return !stopped.load(Ordering::Acquire);
                }
                let mut review = args.clone();
                nola_llm::PrivacyRedactor::redact_json_value(&mut review);
                let event = json!({
                    "kind": "approval_request", "request_id": request,
                    "conversation_id": owner, "run_id": run, "tool": name,
                    "arguments": review, "reason": nola_llm::PrivacyRedactor::redact_text(reason),
                    "allow_session_grant": meta.allow_session_grant,
                    "risk_level": meta.risk_level, "target_preview": meta.target_preview,
                    "expires_at_ms": expires,
                });
                if events.send(event).is_err() {
                    hub.remove_interaction(&owner, &request);
                    return false;
                }
                rx
            };
            while !stopped.load(Ordering::Acquire) && now_ms() < expires {
                match rx.recv_timeout(Duration::from_millis(40)) {
                    Ok(approved) => {
                        let allowed = approved && !stopped.load(Ordering::Acquire);
                        if allowed
                            && meta.allow_session_grant
                            && hub.has_session_grant(&owner, name, &target)
                        {
                            let _ = nola_engine::policy::persist_session_target_approval(
                                &approval_store,
                                &owner,
                                &workspace,
                                name,
                                args,
                            );
                        }
                        return allowed;
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            hub.remove_interaction(&owner, &request);
            false
        }))
    } else {
        None
    };

    let effective_plan_mode = req
        .plan_mode
        .unwrap_or_else(|| nola_engine::is_plan_mode(&store, &req.conversation_id));
    if let Some(explicit_plan_mode) = req.plan_mode {
        let key = format!("plan_mode:{}", req.conversation_id);
        if store.get_kv(&key).ok().flatten().is_some()
            && nola_engine::is_plan_mode(&store, &req.conversation_id) != explicit_plan_mode
        {
            let _ = nola_engine::set_plan_mode(&store, &req.conversation_id, explicit_plan_mode);
        }
    }

    let user_home = suite
        .user_home
        .clone()
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from));
    let workspace_trusted = req.permission_profile == PermissionProfile::AllowAll;
    let mut policy = EffectivePolicy::load(
        &workspace_root,
        user_home.as_deref(),
        workspace_trusted,
        Some(req.permission_profile),
        req.network_allowed,
    )
    .with_plan_mode(effective_plan_mode);
    policy.network_allowed = req.network_allowed;
    crate::web_api::apply_store_user_permission_rules(&store, &mut policy);
    crate::turn_context::apply_local_dev_tools_policy(&mut policy, req.enable_local_dev_tools);
    crate::turn_context::apply_security_domain_policies(&mut policy, &req.turn_policy);

    let run_cfg = AgentRunConfig {
        session_id: Some(req.conversation_id.clone()),
        resume: req.resume,
        route: req.route.clone(),
        frozen_system_blocks: req.frozen_system_blocks.clone(),
        host_capabilities: HostCapabilities {
            interactive_user_input: req.enable_user_input_callback,
            network_allowed: req.network_allowed,
        },
        policy,
        hooks: HookRunner::default(),
        approval: approval_cb,
        max_steps: req.max_steps,
        force_tool_set: ForceToolSet::default(),
        stream: req.stream,
        json_schema: req.json_schema.clone(),
        cancel: Arc::clone(&cancel),
        auto_recall_memory: req.auto_recall_memory,
        inbox: None,
    };

    let mut ctx = ToolContext::new(&workspace_root)
        .with_session_id(req.conversation_id.clone())
        .with_cancel(Arc::clone(&cancel));
    ctx.permission_profile = req.permission_profile;
    ctx.network_allowed = req.network_allowed;
    ctx.interactive_user_input = req.enable_user_input_callback;

    let runtime = crate::shared_conversation_runtime();
    let fail_storage = |error: nola_store::StoreError| {
        let canon = CanonicalError::from(&error);
        let _ = ev_tx.send(json!({
            "kind":"turn_failed", "session_id":req.conversation_id, "run_id":req.run_id,
            "error":canon.user_message, "canonical_error":canon, "error_detail":canon, "cancelled":false,
        }));
    };
    let admission = crate::runtime_state::conversation_commit_guard();
    if !runtime.try_reserve_turn(&req.conversation_id, Arc::clone(&cancel)) {
        let canon = CanonicalError::from_code("conversation_busy", "Conversation already has an active turn");
        let _ = ev_tx.send(json!({
            "kind":"turn_failed", "session_id":req.conversation_id, "run_id":req.run_id,
            "error":canon.user_message, "canonical_error":canon, "error_detail":canon, "cancelled":false,
        }));
        return;
    }
    // A durable owner requires a platform where we can establish process death.
    let checkpoint = cfg!(unix) && req.publish_live_journal && req.persist_user_message;
    let checkpoint_key = format!("embedded_turn:{}", req.conversation_id);
    struct EmbeddedTurnSlotGuard {
        runtime: Arc<nola_engine::ConversationRuntime>,
        store: Store,
        conversation_id: String,
        cancel_flag: Arc<AtomicBool>,
        checkpoint_key: Option<String>,
        run_id: String,
        assistant_message_id: String,
    }
    impl Drop for EmbeddedTurnSlotGuard {
        fn drop(&mut self) {
            if let Some(ref key) = self.checkpoint_key {
                let _ = self.store.with_write_tx(|tx| {
                    if let Some(owner) = tx.get_kv(key)? {
                        if owner["run_id"] == self.run_id
                            && owner["assistant_message_id"] == self.assistant_message_id
                        {
                            tx.delete_kv(key)?;
                        }
                    }
                    Ok(())
                });
            }
            self.runtime
                .release_turn_slot(&self.conversation_id, &self.cancel_flag);
        }
    }
    let mut turn_guard = EmbeddedTurnSlotGuard {
        runtime: Arc::clone(&runtime),
        store: store.clone(),
        conversation_id: req.conversation_id.clone(),
        cancel_flag: Arc::clone(&cancel),
        checkpoint_key: checkpoint.then(|| checkpoint_key.clone()),
        run_id: req.run_id.clone(),
        assistant_message_id: req.assistant_message_id.clone(),
    };
    let mut control_state =
        crate::runtime_state::load_conversation_control_state(&store, &req.conversation_id);
    control_state.plan_mode = effective_plan_mode;
    // Durably persist the user message in SQLite so load_conversation / projection_v1
    // immediately reflects the submitted turn across reloads and switches.
    if req.persist_user_message {
        let created_at_ms = now_ms();
        // Keep the original model context for subsequent turns. Only the
        // presentation projection uses the caption and native file references.
        let mut event = json!({
            "id": req.user_message_id,
            "role": "user",
            "content": req.prompt,
            "created_at_ms": created_at_ms,
        });
        if let Some((caption, payload)) = &req.attachment_caption {
            event["display_text"] = json!(caption);
            event["attachment_payload"] = json!(payload);
        }
        if !req.attachments.is_empty() {
            event["attachments"] = json!(req.attachments);
        }
        if req.is_edited_resend {
            event["is_edited_resend"] = json!(true);
        }
        let admitted = store.with_write_tx(|tx| {
            if tx.get_kv(&format!("conversation_tombstone:{}", req.conversation_id))?.is_some() {
                return Err(nola_store::StoreError::Other("conversation_deleted".into()));
            }
            if tx.get_session(&req.conversation_id)?.is_none() {
                let title = req
                    .attachment_caption
                    .as_ref()
                    .map(|(text, _)| text.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| (!req.prompt.trim().is_empty()).then_some(req.prompt.as_str()))
                    .or_else(|| {
                        req.attachments
                            .first()
                            .and_then(|a| a.str_non_empty(&["name", "filename"]))
                    })
                    .unwrap_or("Attachment");
                let title: String = title.chars().take(48).collect();
                tx.upsert_session(&nola_types::Session {
                    id: req.conversation_id.clone(),
                    title,
                    workspace_root: workspace_root.display().to_string(),
                    model_connection: Some(req.route.connection_id.clone()),
                    model_id: Some(req.route.model.clone()),
                    created_at_ms,
                    updated_at_ms: created_at_ms,
                })?;
            }
            let user = tx.append_event(&req.conversation_id, "user_message", event, 50_000)?;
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
                    "started_at_ms": created_at_ms,
                }))?;
            }
            Ok(())
        });
        if let Err(error) = admitted {
            fail_storage(error);
            return;
        }
        let _ = ev_tx.send(json!({
            "kind": "user_message_committed",
            "conversation_id": req.conversation_id,
            "message_id": req.user_message_id,
        }));
    }

    runtime.set_control_state(&req.conversation_id, control_state);
    runtime.begin_turn(
        &req.conversation_id,
        req.run_id.clone(),
        req.route.model.clone(),
        Arc::clone(&cancel),
    );

    drop(admission);
    let mut journal = if req.publish_live_journal {
        let run_state = json!({
            "conversation_id": req.conversation_id,
            "run_id": req.run_id,
            "assistant_message_id": req.assistant_message_id,
            "status": "running",
            "journal_seq": 0,
            "started_at_ms": now_ms(),
        });
        Some(LiveJournalPublisher::new(
            run_state,
            "core_embedded".into(),
            1,
            Some(workspace_root.clone()),
        ))
    } else {
        None
    };

    let (effective_prompt, effective_media) = compose_turn_user_input(
        &req.prompt,
        req.media,
        &req.attachments,
        req.route.capabilities.native_pdf_input,
    );

    let engine = AgentEngine::new(store.clone(), Arc::new(reg), caller);
    let run_id_ref = req.run_id.clone();

    let result = engine.run_identified(
        &ctx,
        &effective_prompt,
        effective_media,
        run_cfg,
        Some(&run_id_ref),
        |agent_ev| {
            if runtime.active_run_id(&req.conversation_id).as_deref() != Some(&run_id_ref) {
                cancel.store(true, Ordering::Release);
                return;
            }
            runtime.apply_event(&req.conversation_id, &agent_ev);
            if let Some(j) = journal.as_mut() {
                for frame in j.on_agent_event(&store, &agent_ev) {
                    let _ = ev_tx.send(json!({
                        "kind": "journal_committed",
                        "frame": frame,
                    }));
                }
            }
            let normalized = normalize_agent_event(&agent_ev, &run_id_ref);
            let _ = ev_tx.send(normalized);
        },
    );

    planning_state.clear_session(&req.conversation_id);

    // Consume the runtime's finalized output exactly once. Its reset boundary
    // preserves completed steps and discards partial provider attempts.
    let _commit = crate::runtime_state::conversation_commit_guard();
    if runtime.active_run_id(&req.conversation_id).as_deref() != Some(&req.run_id) {
        let _ = ev_tx.send(json!({"kind":"turn_failed","session_id":req.conversation_id,
            "run_id":req.run_id,"error":"cancelled","cancelled":true}));
        return;
    }
    let cancelled = cancel.load(Ordering::Acquire)
        || matches!(&result, Ok(res) if res.cancelled)
        || matches!(&result, Err(nola_engine::AgentError::Cancelled));
    let artifact = match &result {
        Ok(res) => runtime.finish_turn_ok(
            &req.conversation_id, &res.final_text, res.usage.clone(), cancelled,
        ),
        Err(_) if cancelled => runtime.finish_turn_ok(
            &req.conversation_id, "", Default::default(), true,
        ),
        Err(err) => runtime.finish_turn_error_canonical(
            &req.conversation_id, CanonicalError::from(err),
        ),
    };
    let Some(artifact) = artifact else {
        let _ = ev_tx.send(json!({"kind":"turn_failed","session_id":req.conversation_id,
            "run_id":req.run_id,"error":"cancelled","cancelled":true}));
        return;
    };
    let status = if cancelled {
        "cancelled"
    } else if result.is_err() {
        "failed"
    } else if result.as_ref().is_ok_and(|res| res.stop_reason.is_some()) {
        "incomplete"
    } else {
        "completed"
    };
    if req.persist_user_message {
        let tools: Vec<_> = artifact.tool_calls.iter().map(|t| t.to_legacy_web_json()).collect();
        let model_id = (!req.route.model.trim().is_empty()).then_some(req.route.model.as_str());
        let turn_reply_attribution = nola_types::ReplyAttribution::resolve(
            req.expert_id.as_deref(),
            req.expert_name.as_deref(),
            req.execution_backend.as_deref(),
            model_id,
        );
        let mut event = json!({
            "id": req.assistant_message_id,
            "run_id": req.run_id,
            "role": "assistant",
            "content": artifact.text,
            "reasoning": artifact.reasoning,
            "toolCalls": tools,
            "uiSurfaces": artifact.ui_surfaces,
            "status": status,
            "cancelled": cancelled,
            "usage": artifact.usage,
            "created_at_ms": now_ms(),
        });
        if let Some(m) = model_id {
            event["model_id"] = json!(m);
            event["model"] = json!(m);
        }
        if let Some(ref backend) = req.execution_backend {
            event["execution_backend"] = json!(backend);
        }
        if let Some(ref exp_id) = req.expert_id {
            event["expert_id"] = json!(exp_id);
        }
        if let Some(ref exp_name) = req.expert_name {
            event["expert_name"] = json!(exp_name);
        }
        if turn_reply_attribution.kind != nola_types::ReplyAttributionKind::Nola {
            event["reply_attribution"] = json!(turn_reply_attribution);
        }
        if let Err(error) = &result {
            event["error"] = json!(error.user_friendly_message());
        }
        if let Err(error) = store.with_write_tx(|tx| {
            if tx.get_kv(&format!("conversation_tombstone:{}", req.conversation_id))?.is_some() {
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
            fail_storage(error);
            return;
        }
        turn_guard.checkpoint_key = None;
    }
    if let Some(j) = journal.as_mut() {
        for frame in j.finish_and_seal(
            &store, status, &artifact.text, &artifact.reasoning, status == "failed",
        ) {
            let _ = ev_tx.send(json!({"kind": "journal_committed", "frame": frame}));
        }
    }
    let terminal = match result {
        Ok(res) => json!({
            "kind": "turn_completed", "session_id": res.session_id, "run_id": req.run_id,
            "steps": res.steps, "final_text": artifact.text, "usage": res.usage,
            "stop_reason": res.stop_reason, "cancelled": cancelled,
        }),
        Err(err) => {
            let canon = CanonicalError::from(&err);
            json!({
                "kind": "turn_failed", "session_id": req.conversation_id, "run_id": req.run_id,
                "error": err.user_friendly_message(), "canonical_error": canon,
                "error_detail": canon, "cancelled": cancelled,
            })
        }
    };
    let _ = ev_tx.send(terminal);
}

fn normalize_agent_event(ev: &AgentEvent, run_id: &str) -> Value {
    match ev {
        AgentEvent::SessionStarted { session_id, model } => json!({
            "kind": "session_started",
            "session_id": session_id,
            "run_id": run_id,
            "model": model,
        }),
        AgentEvent::TextDelta { delta } => json!({
            "kind": "text_delta",
            "delta": delta,
        }),
        AgentEvent::ReasoningDelta { delta } => json!({
            "kind": "reasoning_delta",
            "delta": delta,
        }),
        AgentEvent::StreamReset => json!({
            "kind": "stream_reset",
        }),
        AgentEvent::ToolStarted {
            call_id,
            name,
            arguments,
        } => {
            let meta = tool_presentation_meta(name);
            json!({
                "kind": "tool_started",
                "call_id": call_id,
                "name": name,
                "arguments": arguments,
                "meta": {
                    "display_category": meta.display_category,
                    "is_plumbing": meta.is_plumbing,
                },
            })
        }
        AgentEvent::ToolFinished {
            call_id,
            name,
            is_error,
            summary,
            effects,
            full_output_ref,
        } => {
            let meta = tool_presentation_meta(name);
            json!({
                "kind": "tool_finished",
                "call_id": call_id,
                "name": name,
                "is_error": is_error,
                "summary": summary,
                "effects": effects,
                "full_output_ref": full_output_ref,
                "meta": {
                    "display_category": meta.display_category,
                    "is_plumbing": meta.is_plumbing,
                },
            })
        }
        AgentEvent::Compacted {
            tokens_before,
            tokens_after,
            micro_tools,
            summary_messages,
        } => json!({
            "kind": "compacted",
            "tokens_before": tokens_before,
            "tokens_after": tokens_after,
            "micro_tools": micro_tools,
            "summary_messages": summary_messages,
        }),
        AgentEvent::TurnCompleted {
            session_id,
            steps,
            usage,
            final_text,
            stop_reason,
            cancelled,
            status,
        } => json!({
            "kind": "engine_turn_completed",
            "session_id": session_id,
            "run_id": run_id,
            "steps": steps,
            "usage": usage,
            "final_text": final_text,
            "stop_reason": stop_reason,
            "cancelled": cancelled,
            "status": status,
        }),
    }
}

fn serialize_structured_messages_for_local_host(req: &StructuredModelRequest) -> Vec<Value> {
    let mut messages = Vec::new();
    let system_text = req
        .frozen_system_prefix
        .iter()
        .map(|b| b.text.as_str())
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if !system_text.is_empty() {
        messages.push(json!({"role": "system", "content": system_text}));
    }
    for msg in &req.history {
        match msg {
            HistoryMessage::User { content, media } => {
                if media.is_empty() {
                    messages.push(json!({"role": "user", "content": content}));
                } else {
                    let mut parts = Vec::new();
                    if !content.is_empty() {
                        parts.push(json!({"type": "text", "text": content}));
                    }
                    for att in media {
                        parts.push(json!({
                            "type": "image_url",
                            "image_url": {
                                "url": format!("data:{};base64,{}", att.mime_type, att.bytes_base64)
                            }
                        }));
                    }
                    messages.push(json!({"role": "user", "content": parts}));
                }
            }
            HistoryMessage::Assistant {
                content,
                reasoning,
                tool_calls,
                ..
            } => {
                let mut m = json!({"role": "assistant", "content": content});
                if let Some(r) = reasoning {
                    m["reasoning"] = Value::String(r.clone());
                }
                if !tool_calls.is_empty() {
                    let tcs: Vec<Value> = tool_calls
                        .iter()
                        .map(|tc| {
                            json!({
                                "id": tc.call_id,
                                "type": "function",
                                "function": {
                                    "name": tc.name,
                                    "arguments": serde_json::to_string(&tc.arguments)
                                        .unwrap_or_else(|_| "{}".into()),
                                }
                            })
                        })
                        .collect();
                    m["tool_calls"] = Value::Array(tcs);
                }
                messages.push(m);
            }
            HistoryMessage::Tool {
                call_id,
                tool_name,
                payload,
                ..
            } => {
                messages.push(json!({
                    "role": "tool",
                    "tool_call_id": call_id,
                    "name": tool_name,
                    "content": payload.to_model_string(),
                }));
            }
        }
    }
    if !req.ephemeral_tail_reminders.is_empty() {
        let reminder_text = req
            .ephemeral_tail_reminders
            .iter()
            .map(|r| r.text.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if !reminder_text.trim().is_empty() {
            messages.push(json!({"role": "user", "content": reminder_text}));
        }
    }
    messages
}

fn parse_local_tool_calls(raw: Option<&Value>) -> Vec<ModelToolCall> {
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .filter_map(|(idx, tc)| {
            let func = tc.get("function").and_then(|v| v.as_object());
            let name = func
                .and_then(|f| f.get("name"))
                .or_else(|| tc.get("name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())?
                .to_string();
            let call_id = tc.str_non_empty(&["call_id", "id"])
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("local_call_{idx}"));
            let raw_args = func
                .and_then(|f| f.get("arguments"))
                .or_else(|| tc.get("arguments"));
            let arguments = match raw_args {
                Some(Value::String(s)) => {
                    serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({}))
                }
                Some(v @ Value::Object(_)) => v.clone(),
                _ => json!({}),
            };
            Some(ModelToolCall {
                call_id,
                name,
                arguments,
            })
        })
        .collect()
}

fn parse_token_usage(raw: Option<&Value>) -> TokenUsage {
    let Some(obj) = raw.and_then(|v| v.as_object()) else {
        return TokenUsage::default();
    };
    let input_tokens = obj.u64_any(&["input_tokens", "prompt_tokens"])
        .unwrap_or(0);
    let output_tokens = obj.u64_any(&["output_tokens", "completion_tokens"])
        .unwrap_or(0);
    let cache_read_tokens = obj.u64_any(&["cache_read_tokens"])
        .unwrap_or(0);
    let cache_write_tokens = obj.u64_any(&["cache_write_tokens"])
        .unwrap_or(0);
    let reasoning_tokens = obj.u64_any(&["reasoning_tokens"])
        .unwrap_or(0);
    TokenUsage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
        usage_reported: input_tokens > 0 || output_tokens > 0,
    }
}

fn parse_media_array(raw: Option<&Value>) -> Vec<MediaAttachment> {
    let Some(arr) = raw.and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let fallback_name = format!("attachment_{idx}");
            let name = item
                .str_non_empty(&["filename", "name"])
                .unwrap_or(&fallback_name);
            let mime = item.str_non_empty(&["mime_type", "mimeType", "media_type", "mediaType"]);
            decode_embedded_attachment_media(item, name, mime)
        })
        .collect()
}

fn decode_embedded_attachment_media(
    att: &Value,
    name: &str,
    explicit_mime: Option<&str>,
) -> Option<MediaAttachment> {
    if let Some(data_url) = att.str_non_empty(&["data_url", "dataUrl"]) {
        let rest = data_url.strip_prefix("data:")?;
        let (meta, payload) = rest.split_once(',')?;
        if !meta.to_ascii_lowercase().contains(";base64") {
            return None;
        }
        let mime = meta
            .split(';')
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(explicit_mime)
            .unwrap_or("application/octet-stream");
        let b64 = payload.trim();
        if b64.is_empty() {
            return None;
        }
        return Some(make_attachment(
            name.to_string(),
            mime.to_string(),
            b64.to_string(),
        ));
    }
    let b64 = att.str_non_empty(&["data_base64", "dataBase64", "bytes_base64", "base64", "data"])?;
    let mime = explicit_mime.unwrap_or("image/png");
    Some(make_attachment(
        name.to_string(),
        mime.to_string(),
        b64.trim().to_string(),
    ))
}

fn decode_base64_bytes(raw_b64: &str) -> Option<Vec<u8>> {
    let cleaned: String = raw_b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    if cleaned.is_empty() {
        return None;
    }
    BASE64_STANDARD.decode(cleaned.as_bytes()).ok()
}

fn append_prompt_block(prompt: &mut String, block: &str) {
    if block.trim().is_empty() {
        return;
    }
    if prompt.trim().is_empty() {
        prompt.clear();
        prompt.push_str(block);
    } else {
        prompt.push_str("\n\n");
        prompt.push_str(block);
    }
}

fn push_unique_media(out: &mut Vec<MediaAttachment>, media: MediaAttachment) {
    if !out
        .iter()
        .any(|existing| existing.sha256 == media.sha256 && existing.mime_type == media.mime_type)
    {
        out.push(media);
    }
}

fn compose_turn_user_input(
    prompt: &str,
    base_media: Vec<MediaAttachment>,
    attachments: &[Value],
    native_pdf_input: bool,
) -> (String, Vec<MediaAttachment>) {
    let mut effective_prompt = prompt.to_string();
    let mut effective_media = Vec::with_capacity(base_media.len() + attachments.len());

    for media in base_media {
        if media.mime_type.eq_ignore_ascii_case("application/pdf") && !native_pdf_input {
            if let Some(raw_bytes) = decode_base64_bytes(&media.bytes_base64) {
                if let Some(extracted) = nola_tools::extract_document_text_from_bytes(
                    &media.filename,
                    &media.mime_type,
                    &raw_bytes,
                ) {
                    let clipped: String = extracted.chars().take(64_000).collect();
                    append_prompt_block(
                        &mut effective_prompt,
                        &format!("[Attached PDF: {}]\n{}", media.filename, clipped),
                    );
                } else {
                    append_prompt_block(
                        &mut effective_prompt,
                        &format!(
                            "[Attached PDF: {} (no selectable text extracted)]",
                            media.filename
                        ),
                    );
                }
            }
        } else {
            push_unique_media(&mut effective_media, media);
        }
    }

    let mut file_ref_lines = Vec::new();
    for (idx, att) in attachments.iter().enumerate() {
        let fallback_name = format!("attachment_{idx}");
        let name = att
            .str_non_empty(&["name", "filename"])
            .unwrap_or(&fallback_name);
        let explicit_text = att.str_non_empty(&["extracted_text", "extractedText", "text"]);
        let explicit_mime =
            att.str_non_empty(&["mime_type", "mimeType", "media_type", "mediaType"]);
        let explicit_path = att.str_non_empty(&["path"]);

        if let Some(media) = decode_embedded_attachment_media(att, name, explicit_mime) {
            let lower_mime = media.mime_type.to_ascii_lowercase();
            if lower_mime.starts_with("image/") {
                push_unique_media(&mut effective_media, media);
                if let Some(text) = explicit_text {
                    let clipped: String = text.chars().take(64_000).collect();
                    append_prompt_block(
                        &mut effective_prompt,
                        &format!("[Attached file: {name}]\n{clipped}"),
                    );
                }
            } else if lower_mime == "application/pdf" {
                if native_pdf_input {
                    push_unique_media(&mut effective_media, media);
                } else if let Some(text) = explicit_text {
                    let clipped: String = text.chars().take(64_000).collect();
                    append_prompt_block(
                        &mut effective_prompt,
                        &format!("[Attached PDF: {name}]\n{clipped}"),
                    );
                } else if let Some(raw_bytes) = decode_base64_bytes(&media.bytes_base64) {
                    if let Some(extracted) = nola_tools::extract_document_text_from_bytes(
                        &media.filename,
                        &media.mime_type,
                        &raw_bytes,
                    ) {
                        let clipped: String = extracted.chars().take(64_000).collect();
                        append_prompt_block(
                            &mut effective_prompt,
                            &format!("[Attached PDF: {name}]\n{clipped}"),
                        );
                    } else {
                        append_prompt_block(
                            &mut effective_prompt,
                            &format!("[Attached PDF: {name} (no selectable text extracted)]"),
                        );
                    }
                }
            } else if let Some(text) = explicit_text {
                let clipped: String = text.chars().take(64_000).collect();
                append_prompt_block(
                    &mut effective_prompt,
                    &format!("[Attached file: {name}]\n{clipped}"),
                );
            } else if let Some(raw_bytes) = decode_base64_bytes(&media.bytes_base64) {
                if let Some(extracted) = nola_tools::extract_document_text_from_bytes(
                    &media.filename,
                    &media.mime_type,
                    &raw_bytes,
                ) {
                    let clipped: String = extracted.chars().take(64_000).collect();
                    append_prompt_block(
                        &mut effective_prompt,
                        &format!("[Attached file: {name}]\n{clipped}"),
                    );
                } else {
                    append_prompt_block(
                        &mut effective_prompt,
                        &format!("[Attached media: {name} ({})]", media.mime_type),
                    );
                }
            } else {
                append_prompt_block(
                    &mut effective_prompt,
                    &format!("[Attached media: {name} ({})]", media.mime_type),
                );
            }
        } else if let Some(text) = explicit_text {
            let clipped: String = text.chars().take(64_000).collect();
            append_prompt_block(
                &mut effective_prompt,
                &format!("[Attached file: {name}]\n{clipped}"),
            );
        } else if let Some(path) = explicit_path {
            let mime = explicit_mime.unwrap_or("application/octet-stream");
            file_ref_lines.push(format!("- {name} ({mime}): {path}"));
        } else if let Some(mime) = explicit_mime {
            append_prompt_block(
                &mut effective_prompt,
                &format!("[Attached media: {name} ({mime})]"),
            );
        }
    }

    if !file_ref_lines.is_empty() {
        append_prompt_block(
            &mut effective_prompt,
            &format!(
                "[Attached files — inspect directly with read_file]\n{}",
                file_ref_lines.join("\n")
            ),
        );
    }

    (effective_prompt, effective_media)
}

fn parse_approval_reply(reply: &Value) -> Option<ApprovalResolution> {
    let approved = match reply.get("approved") {
        Some(value) => Some(value.as_bool()?),
        None => None,
    };
    let decision = match reply.get("decision") {
        None if approved? => ApprovalResolution::AllowOnce,
        None => ApprovalResolution::Deny,
        Some(value) => match value.as_str()?.trim().to_ascii_lowercase().as_str() {
            "allow_once" | "allow" | "approve" | "approved" | "yes" | "true" => ApprovalResolution::AllowOnce,
            "allow_conversation" | "allow_session" => ApprovalResolution::AllowSession,
            "allow_always" => ApprovalResolution::AllowAlways,
            "deny" | "reject" | "no" | "false" => ApprovalResolution::Deny,
            _ => return None,
        },
    };
    approved.is_none_or(|value| value == decision.is_allowed()).then_some(decision)
}
