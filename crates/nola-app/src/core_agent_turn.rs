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
                    ev_tx,
                );
            })
            .map_err(|e| format!("failed to spawn Core agent turn worker: {e}"))?;

        Ok(Self {
            rx: ev_rx,
            cancel,
            pending,
            worker: Some(worker),
        })
    }

    /// Poll the next normalized event or host callback request, blocking up to `wait_ms`.
    pub fn poll(&self, wait_ms: u32) -> Value {
        let timeout = Duration::from_millis(u64::from(wait_ms).min(30_000));
        match self.rx.recv_timeout(timeout) {
            Ok(ev) => ev,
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
        let req_id = format!("req-{seq}");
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
}

fn parse_turn_request(store: &Store, req: &Value) -> Result<ParsedTurnRequest, String> {
    let obj = req
        .as_object()
        .ok_or_else(|| "Core agent turn request must be a JSON object".to_string())?;
    let prompt = obj.str_non_empty(&["prompt", "user_message"])
        .ok_or_else(|| "missing non-empty 'prompt'".to_string())?
        .to_string();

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

    let resume = obj.bool_any(&["resume"]).unwrap_or(true);
    let media = parse_media_array(obj.get("media"));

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
    let explicit_permission_override = obj
        .str_any(&["permission_profile", "permissionProfile"])
        .and_then(|s| PermissionProfile::parse_strict(s).ok());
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

    Ok(ParsedTurnRequest {
        conversation_id,
        run_id,
        user_message_id,
        assistant_message_id,
        persist_user_message,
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

    let approval_cb: Option<ApprovalCallback> = if req.enable_approval_callback {
        let bridge_appr = bridge.clone();
        Some(Arc::new(move |spec: &ToolSpec, args: &Value, reason: &str| {
            let ev = json!({
                "kind": "approval_request",
                "tool": spec.schema.name,
                "arguments": args,
                "reason": reason,
            });
            match bridge_appr.request_once(ev, Duration::from_secs(300)) {
                Ok(reply) => parse_approval_reply(&reply),
                Err(_) => false,
            }
        }))
    } else {
        None
    };

    let mut policy = EffectivePolicy::load(
        &workspace_root,
        None,
        true,
        Some(req.permission_profile),
        req.network_allowed,
    );
    policy.network_allowed = req.network_allowed;
    crate::web_api::apply_store_user_permission_rules(&store, &mut policy);
    crate::turn_context::apply_local_dev_tools_policy(&mut policy, req.enable_local_dev_tools);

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
    let control_state =
        crate::runtime_state::load_conversation_control_state(&store, &req.conversation_id);
    runtime.set_control_state(&req.conversation_id, control_state);
    runtime.begin_turn(
        &req.conversation_id,
        req.run_id.clone(),
        req.route.model.clone(),
        Arc::clone(&cancel),
    );

    // Durably persist the user message in SQLite so load_conversation / projection_v1
    // immediately reflects the submitted turn across reloads and switches.
    if req.persist_user_message {
        let created_at_ms = now_ms();
        if store.get_session(&req.conversation_id).ok().flatten().is_none() {
            let title: String = req.prompt.chars().take(48).collect();
            let _ = store.upsert_session(&nola_types::Session {
                id: req.conversation_id.clone(),
                title,
                workspace_root: workspace_root.display().to_string(),
                model_connection: Some(req.route.connection_id.clone()),
                model_id: Some(req.route.model.clone()),
                created_at_ms,
                updated_at_ms: created_at_ms,
            });
        }
        let _ = store.append_event(
            &req.conversation_id,
            "user_message",
            json!({
                "id": req.user_message_id,
                "role": "user",
                "content": req.prompt,
                "created_at_ms": created_at_ms,
            }),
            50_000,
        );
        let _ = ev_tx.send(json!({
            "kind": "user_message_committed",
            "conversation_id": req.conversation_id,
            "message_id": req.user_message_id,
        }));
    }

    let mut journal = if req.publish_live_journal {
        let run_state = json!({
            "conversation_id": req.conversation_id,
            "run_id": req.run_id,
            "assistant_message_id": req.assistant_message_id,
            "status": "running",
            "journal_identity": format!("core-turn:{}", req.conversation_id),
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

    let engine = AgentEngine::new(store.clone(), Arc::new(reg), caller);
    let mut accumulated_reasoning = String::new();
    let run_id_ref = req.run_id.clone();

    let result = engine.run_identified(
        &ctx,
        &req.prompt,
        req.media,
        run_cfg,
        Some(&run_id_ref),
        |agent_ev| {
            runtime.apply_event(&req.conversation_id, &agent_ev);
            if let AgentEvent::ReasoningDelta { delta } = &agent_ev {
                accumulated_reasoning.push_str(delta);
            }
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

    match result {
        Ok(res) => {
            let status = if res.cancelled || cancel.load(Ordering::Acquire) {
                "cancelled"
            } else {
                "completed"
            };
            runtime.finish_turn_ok(
                &req.conversation_id,
                &res.final_text,
                res.usage.clone(),
                status == "cancelled",
            );
            if let Some(j) = journal.as_mut() {
                for frame in j.finish_and_seal(
                    &store,
                    status,
                    &res.final_text,
                    &accumulated_reasoning,
                    false,
                ) {
                    let _ = ev_tx.send(json!({
                        "kind": "journal_committed",
                        "frame": frame,
                    }));
                }
            }
            if req.persist_user_message {
                let _ = store.append_event(
                    &req.conversation_id,
                    "chat_assistant",
                    json!({
                        "id": req.assistant_message_id,
                        "run_id": req.run_id,
                        "role": "assistant",
                        "content": res.final_text,
                        "reasoning": accumulated_reasoning,
                        "status": status,
                        "usage": res.usage,
                        "created_at_ms": now_ms(),
                    }),
                    50_000,
                );
            }
            let _ = ev_tx.send(json!({
                "kind": "turn_completed",
                "session_id": res.session_id,
                "run_id": req.run_id,
                "steps": res.steps,
                "final_text": res.final_text,
                "usage": res.usage,
                "stop_reason": res.stop_reason,
                "cancelled": status == "cancelled",
            }));
        }
        Err(err) => {
            let cancelled = matches!(err, nola_engine::AgentError::Cancelled)
                || cancel.load(Ordering::Acquire);
            let msg = err.user_friendly_message();
            let canon = CanonicalError::from(&err);
            let status = if cancelled { "cancelled" } else { "failed" };
            runtime.finish_turn_error(&req.conversation_id, msg.clone());
            if let Some(j) = journal.as_mut() {
                for frame in j.finish_and_seal(
                    &store,
                    status,
                    &msg,
                    &accumulated_reasoning,
                    !cancelled,
                ) {
                    let _ = ev_tx.send(json!({
                        "kind": "journal_committed",
                        "frame": frame,
                    }));
                }
            }
            if req.persist_user_message {
                let _ = store.append_event(
                    &req.conversation_id,
                    "chat_assistant",
                    json!({
                        "id": req.assistant_message_id,
                        "run_id": req.run_id,
                        "role": "assistant",
                        "content": if cancelled { "" } else { msg.as_str() },
                        "reasoning": accumulated_reasoning,
                        "status": status,
                        "error": msg,
                        "cancelled": cancelled,
                        "created_at_ms": now_ms(),
                    }),
                    50_000,
                );
            }
            let _ = ev_tx.send(json!({
                "kind": "turn_failed",
                "session_id": req.conversation_id,
                "run_id": req.run_id,
                "error": msg,
                "canonical_error": canon,
                "cancelled": cancelled,
            }));
        }
    }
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
        } => json!({
            "kind": "engine_turn_completed",
            "session_id": session_id,
            "run_id": run_id,
            "steps": steps,
            "usage": usage,
            "final_text": final_text,
            "stop_reason": stop_reason,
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
            let b64 = item.str_any(&["bytes_base64", "base64", "data"])
                .filter(|s| !s.trim().is_empty())?;
            let mime = item.str_or(&["mime_type", "mimeType"], "image/png");
            let filename = item.str_any(&["filename", "name"])
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("attachment_{idx}"));
            Some(make_attachment(filename, mime.to_string(), b64.to_string()))
        })
        .collect()
}

fn parse_approval_reply(reply: &Value) -> bool {
    if let Some(b) = reply.bool_any(&["approved"]) {
        return b;
    }
    if let Some(decision) = reply.str_any(&["decision"]) {
        return matches!(
            decision.trim().to_ascii_lowercase().as_str(),
            "allow_once" | "allow_conversation" | "allow" | "approve" | "approved" | "yes" | "true"
        );
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn test_env() -> (tempfile::TempDir, Store, Arc<ModulesSuite>, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nola.db");
        let store = Store::open(&db_path).unwrap();
        let ws = dir.path().join("ws");
        std::fs::create_dir_all(&ws).unwrap();
        let suite = Arc::new(ModulesSuite::new(
            store.clone(),
            ws.clone(),
            Some(dir.path().to_path_buf()),
        ));
        (dir, store, suite, ws)
    }

    #[test]
    fn remote_llm_turn_executes_device_tool_with_approval_and_persists_journal() {
        let (_dir, store, suite, ws) = test_env();
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let call_count = Arc::new(AtomicUsize::new(0));
        let calls_srv = Arc::clone(&call_count);

        let srv_handle = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok(mut req) = server.recv() else { break };
                let mut body = String::new();
                let _ = req.as_reader().read_to_string(&mut body);
                let step = calls_srv.fetch_add(1, Ordering::SeqCst);
                let resp_json = if step == 0 {
                    json!({
                        "id": "chatcmpl-1",
                        "model": "mock-remote",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "",
                                "tool_calls": [{
                                    "id": "call_loc_1",
                                    "type": "function",
                                    "function": {
                                        "name": "device_create_reminder",
                                        "arguments": "{\"title\":\"Buy milk\"}"
                                    }
                                }]
                            },
                            "finish_reason": "tool_calls"
                        }],
                        "usage": {"prompt_tokens": 20, "completion_tokens": 10}
                    })
                } else {
                    assert!(
                        body.contains("rem-42"),
                        "second step should include device tool output, got: {body}"
                    );
                    json!({
                        "id": "chatcmpl-2",
                        "model": "mock-remote",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "Reminder created (rem-42)."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 35, "completion_tokens": 8}
                    })
                };
                let resp = tiny_http::Response::from_string(resp_json.to_string()).with_header(
                    tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                );
                let _ = req.respond(resp);
            }
        });

        let pump = CoreAgentTurnPump::start(
            store.clone(),
            suite,
            ws,
            &json!({
                "conversation_id": "conv-e2e-remote",
                "prompt": "Remind me to buy milk",
                "stream": false,
                "mobile_safe_builtins": true,
                "permission_profile": "cautious",
                "route": {
                    "mode": "remote",
                    "protocol": "openai_chat",
                    "endpoint": format!("http://{addr}/v1"),
                    "api_key": "test-key",
                    "model": "mock-remote"
                },
                "device_tools": [{
                    "name": "device_create_reminder",
                    "description": "Create an OS reminder",
                    "parameters": {
                        "type": "object",
                        "properties": { "title": { "type": "string" } },
                        "required": ["title"]
                    },
                    "read_only": false
                }]
            }),
        )
        .unwrap();

        let mut saw_approval = false;
        let mut saw_device_tool = false;
        let mut saw_journal = false;
        let mut final_text = String::new();

        for _ in 0..100 {
            let ev = pump.poll(500);
            match ev["kind"].as_str().unwrap_or("") {
                "idle" => continue,
                "approval_request" => {
                    saw_approval = true;
                    assert_eq!(ev["tool"], "device_create_reminder");
                    let ack = pump.respond(&json!({
                        "request_id": ev["request_id"],
                        "approved": true
                    }));
                    assert_eq!(ack["ok"], true);
                }
                "device_tool_request" => {
                    saw_device_tool = true;
                    assert_eq!(ev["tool_name"], "device_create_reminder");
                    assert_eq!(ev["arguments"]["title"], "Buy milk");
                    let ack = pump.respond(&json!({
                        "request_id": ev["request_id"],
                        "is_error": false,
                        "output": {"id": "rem-42", "status": "created"}
                    }));
                    assert_eq!(ack["ok"], true);
                }
                "journal_committed" => {
                    saw_journal = true;
                }
                "turn_completed" => {
                    final_text = ev["final_text"].as_str().unwrap_or("").to_string();
                    break;
                }
                "turn_failed" => panic!("unexpected turn failure: {ev}"),
                "eof" => break,
                _ => {}
            }
        }

        srv_handle.join().unwrap();
        assert!(saw_approval, "mutating device tool must request approval under cautious profile");
        assert!(saw_device_tool, "device tool must callback to client host");
        assert!(saw_journal, "live journal must publish canonical parts");
        assert_eq!(final_text, "Reminder created (rem-42).");
        assert_eq!(call_count.load(Ordering::SeqCst), 2);
        assert!(store.get_session("conv-e2e-remote").unwrap().is_some());
    }

    #[test]
    fn local_host_model_turn_streams_deltas_and_runs_device_tool() {
        let (_dir, store, suite, ws) = test_env();
        let pump = CoreAgentTurnPump::start(
            store,
            suite,
            ws,
            &json!({
                "conversation_id": "conv-local-host",
                "prompt": "Where am I?",
                "mobile_safe_builtins": true,
                "permission_profile": "allow_all",
                "route": {
                    "mode": "local_host",
                    "model": "qwen3-4b-mlx"
                },
                "device_tools": [{
                    "name": "device_get_location",
                    "description": "Read device city",
                    "parameters": {"type": "object", "properties": {}},
                    "read_only": true
                }]
            }),
        )
        .unwrap();

        let mut model_steps = 0usize;
        let mut streamed_text = String::new();
        let mut completed_text = String::new();

        for _ in 0..100 {
            let ev = pump.poll(500);
            match ev["kind"].as_str().unwrap_or("") {
                "idle" => continue,
                "local_model_request" => {
                    model_steps += 1;
                    let req_id = ev["request_id"].as_str().unwrap().to_string();
                    if model_steps == 1 {
                        let ack = pump.respond(&json!({
                            "request_id": req_id,
                            "kind": "completed",
                            "content": "",
                            "tool_calls": [{
                                "call_id": "lc-1",
                                "name": "device_get_location",
                                "arguments": {}
                            }],
                            "stop_reason": "tool_use"
                        }));
                        assert_eq!(ack["ok"], true);
                    } else {
                        assert_eq!(
                            pump.respond(&json!({
                                "request_id": req_id,
                                "kind": "text_delta",
                                "delta": "You are in "
                            }))["ok"],
                            true
                        );
                        assert_eq!(
                            pump.respond(&json!({
                                "request_id": req_id,
                                "kind": "text_delta",
                                "delta": "Tokyo."
                            }))["ok"],
                            true
                        );
                        assert_eq!(
                            pump.respond(&json!({
                                "request_id": req_id,
                                "kind": "completed",
                                "content": "You are in Tokyo.",
                                "stop_reason": "end_turn",
                                "usage": {"input_tokens": 50, "output_tokens": 5}
                            }))["ok"],
                            true
                        );
                    }
                }
                "device_tool_request" => {
                    assert_eq!(ev["tool_name"], "device_get_location");
                    let ack = pump.respond(&json!({
                        "request_id": ev["request_id"],
                        "is_error": false,
                        "output": "Tokyo, Japan"
                    }));
                    assert_eq!(ack["ok"], true);
                }
                "text_delta" => {
                    streamed_text.push_str(ev["delta"].as_str().unwrap_or(""));
                }
                "turn_completed" => {
                    completed_text = ev["final_text"].as_str().unwrap_or("").to_string();
                    break;
                }
                "turn_failed" => panic!("unexpected local turn failure: {ev}"),
                "eof" => break,
                _ => {}
            }
        }

        assert_eq!(model_steps, 2);
        assert_eq!(streamed_text, "You are in Tokyo.");
        assert_eq!(completed_text, "You are in Tokyo.");
    }

    #[test]
    fn cancel_unblocks_waiting_local_host_callback_cleanly() {
        let (_dir, store, suite, ws) = test_env();
        let pump = CoreAgentTurnPump::start(
            store,
            suite,
            ws,
            &json!({
                "conversation_id": "conv-cancel-test",
                "prompt": "Hello",
                "mobile_safe_builtins": true,
                "route": { "mode": "local_host", "model": "mlx-test" }
            }),
        )
        .unwrap();

        let mut saw_request = false;
        let mut saw_cancelled = false;
        for _ in 0..60 {
            let ev = pump.poll(300);
            match ev["kind"].as_str().unwrap_or("") {
                "local_model_request" => {
                    saw_request = true;
                    pump.cancel();
                }
                "turn_failed" | "turn_completed" => {
                    saw_cancelled = ev["cancelled"].as_bool().unwrap_or(false);
                    break;
                }
                "eof" => break,
                _ => {}
            }
        }
        assert!(saw_request);
        assert!(saw_cancelled, "cancelling pump should report cancelled=true");
    }

    #[test]
    fn mobile_e2e_inline_think_and_tool_call_persists_exact_ids_and_projection() {
        let (_dir, store, suite, ws) = test_env();
        let sse1 = concat!(
            "data: {\"id\":\"cmpl-1\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"<thi\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-1\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"nk>需要先查一下资料</thi\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-1\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"nk>我来帮你查一下。<tool_\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-1\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"call>device_calendar_list<arg_key>days</arg_key><arg_value>3</arg_value></tool_call>\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-1\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":30,\"completion_tokens\":20,\"total_tokens\":50}}\n\n",
            "data: [DONE]\n\n"
        );
        let sse2 = concat!(
            "data: {\"id\":\"cmpl-2\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"未来3天有1个日程：周三 10:00 产品评审。\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"cmpl-2\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":60,\"completion_tokens\":25,\"total_tokens\":85}}\n\n",
            "data: [DONE]\n\n"
        );
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let endpoint = format!("http://{addr}/v1");
        let responses = vec![sse1.to_string(), sse2.to_string()];
        let srv_handle = std::thread::spawn(move || {
            for body in responses {
                let Ok(mut req) = server.recv() else { break };
                let mut req_body = String::new();
                let _ = req.as_reader().read_to_string(&mut req_body);
                let resp = tiny_http::Response::from_string(body).with_header(
                    tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
                );
                let _ = req.respond(resp);
            }
        });

        let pump = CoreAgentTurnPump::start(
            store.clone(),
            Arc::clone(&suite),
            ws,
            &json!({
                "conversation_id": "conv-mobile-e2e-1",
                "run_id": "run-e2e-1",
                "user_message_id": "usr-e2e-1",
                "assistant_message_id": "asst-e2e-1",
                "prompt": "帮我查一下未来三天的日程",
                "mobile_safe_builtins": true,
                "publish_live_journal": true,
                "persist_user_message": true,
                "permission_profile": "allow_all",
                "route": {
                    "protocol": "openai_chat",
                    "endpoint": endpoint,
                    "api_key": "test-key",
                    "model": "glm-4",
                    "capabilities": {
                        "toolCalls": true,
                        "reasoning": true,
                        "samplingParameters": true,
                        "streamReasoning": true
                    }
                },
                "device_tools": [{
                    "name": "device_calendar_list",
                    "description": "List upcoming calendar events",
                    "parameters": {
                        "type": "object",
                        "properties": { "days": { "type": "integer" } },
                        "required": ["days"]
                    },
                    "read_only": true,
                    "domain": "system"
                }]
            }),
        )
        .expect("start mobile e2e pump");

        let mut saw_user_committed = false;
        let mut saw_device_tool = false;
        let mut streamed_text = String::new();
        let mut streamed_reasoning = String::new();
        let mut final_text = String::new();

        for _ in 0..160 {
            let ev = pump.poll(300);
            match ev["kind"].as_str().unwrap_or("") {
                "user_message_committed" => {
                    assert_eq!(ev["message_id"], "usr-e2e-1");
                    saw_user_committed = true;
                }
                "text_delta" => {
                    streamed_text.push_str(ev["delta"].as_str().unwrap_or(""));
                }
                "reasoning_delta" => {
                    streamed_reasoning.push_str(ev["delta"].as_str().unwrap_or(""));
                }
                "device_tool_request" => {
                    assert_eq!(ev["tool_name"], "device_calendar_list");
                    assert_eq!(ev["arguments"]["days"], json!(3));
                    saw_device_tool = true;
                    let ack = pump.respond(&json!({
                        "request_id": ev["request_id"],
                        "is_error": false,
                        "output": { "events": [{ "title": "产品评审", "when": "周三 10:00" }] }
                    }));
                    assert_eq!(ack["ok"], true);
                }
                "turn_completed" => {
                    final_text = ev["final_text"].as_str().unwrap_or("").to_string();
                    break;
                }
                "turn_failed" => panic!("unexpected turn_failed: {ev}"),
                "eof" => break,
                _ => {}
            }
        }

        assert!(saw_user_committed, "must emit user_message_committed");
        assert!(saw_device_tool, "must parse inline XML tool_call and invoke device tool");
        assert_eq!(streamed_reasoning, "需要先查一下资料");
        assert!(!streamed_text.contains("<tool_call>"), "raw tool_call leaked: {streamed_text}");
        assert!(!streamed_text.contains("<arg_key>"), "raw arg_key leaked: {streamed_text}");
        assert!(!streamed_text.contains("<think>"), "raw think leaked: {streamed_text}");
        assert_eq!(
            final_text,
            "我来帮你查一下。\n\n未来3天有1个日程：周三 10:00 产品评审。"
        );

        // Verify the exact SQLite projection & terminal seal that iOS ChatView and Android ChatViewModel read!
        let (msgs, _) = crate::web_api::reconstruct_v2_messages(&store, "conv-mobile-e2e-1");
        assert_eq!(msgs.len(), 2, "expected user + assistant messages, got: {msgs:?}");
        assert_eq!(msgs[0]["id"], "usr-e2e-1");
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[1]["id"], "asst-e2e-1");
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(
            msgs[1]["content"],
            "我来帮你查一下。\n\n未来3天有1个日程：周三 10:00 产品评审。"
        );
        assert_eq!(msgs[1]["reasoning"], "需要先查一下资料");
        assert!(!msgs[1]["content"].as_str().unwrap_or("").contains("<tool_call>"));

        let seal = store
            .get_kv("run_terminal_seal:conv-mobile-e2e-1:run-e2e-1")
            .expect("read seal");
        assert!(seal.is_some(), "terminal seal must be persisted for mobile clients");

        // Verify daemon's load_conversation_projection_window_v1 returns both messages cleanly.
        let win_resp = crate::daemon::dispatch_command(
            &store,
            &suite,
            "load_conversation_projection_window_v1",
            &json!({
                "conversation_id": "conv-mobile-e2e-1",
                "limit": 20
            }),
        )
        .expect("projection window should succeed");
        let proj_msgs = win_resp["projection"]["messages"]
            .as_array()
            .expect("projection.messages array");
        assert_eq!(proj_msgs.len(), 2, "projection window messages: {proj_msgs:?}");
        assert_eq!(proj_msgs[0]["id"], "usr-e2e-1");
        assert_eq!(proj_msgs[1]["id"], "asst-e2e-1");
        let _ = srv_handle.join();
    }

    #[test]
    fn e2e_long_task_multi_tool_approval_and_multi_turn_resume() {
        let (_dir, store, suite, ws) = test_env();
        let captured_bodies: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let captured_srv = Arc::clone(&captured_bodies);

        // 4 steps in Turn 1 + 1 step in Turn 2 = 5 SSE responses.
        let sse_step1 = concat!(
            "data: {\"id\":\"lt-1\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"<think>第一步先记录偏好</think>收到，开始处理。<tool_call>memory_store<arg_key>content</arg_key><arg_value>用户偏好周三上午开产品评审</arg_value><arg_key>tags</arg_key><arg_value>[\\\"schedule\\\"]</arg_value></tool_call>\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"lt-1\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":40,\"completion_tokens\":25,\"total_tokens\":65}}\n\n",
            "data: [DONE]\n\n"
        );
        // Step 2: parallel read-only tools (Rust-native memory_search + OS-native device_calendar_list)
        let sse_step2 = concat!(
            "data: {\"id\":\"lt-2\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_mem_2\",\"type\":\"function\",\"function\":{\"name\":\"memory_search\",\"arguments\":\"{\\\"query\\\":\\\"产品评审\\\"}\"}},{\"index\":1,\"id\":\"call_cal_2\",\"type\":\"function\",\"function\":{\"name\":\"device_calendar_list\",\"arguments\":\"{\\\"days\\\":7}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"lt-2\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":80,\"completion_tokens\":30,\"total_tokens\":110}}\n\n",
            "data: [DONE]\n\n"
        );
        // Step 3: write device tool requiring approval under cautious profile
        let sse_step3 = concat!(
            "data: {\"id\":\"lt-3\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_rem_3\",\"type\":\"function\",\"function\":{\"name\":\"device_create_reminder\",\"arguments\":\"{\\\"title\\\":\\\"准备产品评审材料\\\"}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"lt-3\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}],\"usage\":{\"prompt_tokens\":120,\"completion_tokens\":20,\"total_tokens\":140}}\n\n",
            "data: [DONE]\n\n"
        );
        // Step 4: Turn 1 final synthesis
        let sse_step4 = concat!(
            "data: {\"id\":\"lt-4\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"已记住你的偏好、核对未来7天日程，并创建了提醒「准备产品评审材料」（rem-99）。\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"lt-4\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":160,\"completion_tokens\":30,\"total_tokens\":190}}\n\n",
            "data: [DONE]\n\n"
        );
        // Turn 2: multi-turn resume verification
        let sse_turn2 = concat!(
            "data: {\"id\":\"lt-5\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"上一轮创建的提醒编号是 rem-99。\"},\"finish_reason\":null}]}\n\n",
            "data: {\"id\":\"lt-5\",\"model\":\"glm-4\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":200,\"completion_tokens\":15,\"total_tokens\":215}}\n\n",
            "data: [DONE]\n\n"
        );

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let endpoint = format!("http://{addr}/v1");
        let responses = vec![
            sse_step1.to_string(),
            sse_step2.to_string(),
            sse_step3.to_string(),
            sse_step4.to_string(),
            sse_turn2.to_string(),
        ];
        let srv_handle = std::thread::spawn(move || {
            for body in responses {
                let Ok(mut req) = server.recv() else { break };
                let mut req_body = String::new();
                let _ = req.as_reader().read_to_string(&mut req_body);
                captured_srv.lock().unwrap().push(req_body);
                let resp = tiny_http::Response::from_string(body).with_header(
                    tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
                );
                let _ = req.respond(resp);
            }
        });

        let device_tools = json!([
            {
                "name": "device_calendar_list",
                "description": "List upcoming calendar events",
                "parameters": {
                    "type": "object",
                    "properties": { "days": { "type": "integer" } },
                    "required": ["days"]
                },
                "read_only": true,
                "domain": "system"
            },
            {
                "name": "device_create_reminder",
                "description": "Create an OS reminder",
                "parameters": {
                    "type": "object",
                    "properties": { "title": { "type": "string" } },
                    "required": ["title"]
                },
                "read_only": false,
                "domain": "process"
            }
        ]);

        // --- Turn 1 ---
        let pump1 = CoreAgentTurnPump::start(
            store.clone(),
            Arc::clone(&suite),
            ws.clone(),
            &json!({
                "conversation_id": "conv-long-e2e",
                "run_id": "run-long-1",
                "user_message_id": "usr-long-1",
                "assistant_message_id": "asst-long-1",
                "prompt": "记住我喜欢周三上午开产品评审，查下未来一周日程，并帮我建一个准备材料的提醒",
                "mobile_safe_builtins": true,
                "publish_live_journal": true,
                "persist_user_message": true,
                "permission_profile": "cautious",
                "route": {
                    "protocol": "openai_chat",
                    "endpoint": endpoint,
                    "api_key": "k-test",
                    "model": "glm-4",
                    "capabilities": { "toolCalls": true, "reasoning": true, "samplingParameters": true, "streamReasoning": true }
                },
                "device_tools": device_tools
            }),
        )
        .expect("start turn 1");

        let mut tools_started: Vec<String> = Vec::new();
        let mut saw_approval = false;
        let mut t1_streamed = String::new();
        let mut t1_final = String::new();
        for _ in 0..300 {
            let ev = pump1.poll(300);
            match ev["kind"].as_str().unwrap_or("") {
                "text_delta" => t1_streamed.push_str(ev["delta"].as_str().unwrap_or("")),
                "tool_started" => tools_started.push(ev["name"].as_str().unwrap_or("").to_string()),
                "approval_request" => {
                    assert_eq!(ev["tool"], "device_create_reminder");
                    saw_approval = true;
                    assert_eq!(
                        pump1.respond(&json!({ "request_id": ev["request_id"], "approved": true }))["ok"],
                        true
                    );
                }
                "device_tool_request" => {
                    let tool = ev["tool_name"].as_str().unwrap_or("");
                    let out = match tool {
                        "device_calendar_list" => json!({ "events": [{ "title": "产品评审", "day": "周三" }] }),
                        "device_create_reminder" => json!({ "id": "rem-99", "title": ev["arguments"]["title"] }),
                        other => panic!("unexpected device tool: {other}"),
                    };
                    assert_eq!(
                        pump1.respond(&json!({
                            "request_id": ev["request_id"],
                            "is_error": false,
                            "output": out
                        }))["ok"],
                        true
                    );
                }
                "turn_completed" => {
                    t1_final = ev["final_text"].as_str().unwrap_or("").to_string();
                    break;
                }
                "turn_failed" => panic!("turn 1 failed: {ev}"),
                "eof" => break,
                _ => {}
            }
        }
        drop(pump1);

        assert!(saw_approval, "write device tool under cautious must ask approval");
        assert!(tools_started.contains(&"memory_store".to_string()), "tools: {tools_started:?}");
        assert!(tools_started.contains(&"memory_search".to_string()), "tools: {tools_started:?}");
        assert!(tools_started.contains(&"device_calendar_list".to_string()), "tools: {tools_started:?}");
        assert!(tools_started.contains(&"device_create_reminder".to_string()), "tools: {tools_started:?}");
        assert!(!t1_streamed.contains("<tool_call>") && !t1_streamed.contains("<think>"));
        assert!(t1_final.contains("rem-99"), "t1_final: {t1_final}");

        // --- Turn 2: Resume same conversation ---
        let pump2 = CoreAgentTurnPump::start(
            store.clone(),
            Arc::clone(&suite),
            ws,
            &json!({
                "conversation_id": "conv-long-e2e",
                "run_id": "run-long-2",
                "user_message_id": "usr-long-2",
                "assistant_message_id": "asst-long-2",
                "prompt": "刚才建的提醒编号是什么？",
                "resume": true,
                "mobile_safe_builtins": true,
                "publish_live_journal": true,
                "persist_user_message": true,
                "permission_profile": "cautious",
                "route": {
                    "protocol": "openai_chat",
                    "endpoint": endpoint,
                    "api_key": "k-test",
                    "model": "glm-4",
                    "capabilities": { "toolCalls": true, "reasoning": true, "samplingParameters": true, "streamReasoning": true }
                },
                "device_tools": device_tools
            }),
        )
        .expect("start turn 2");

        let mut t2_final = String::new();
        for _ in 0..120 {
            let ev = pump2.poll(300);
            match ev["kind"].as_str().unwrap_or("") {
                "turn_completed" => {
                    t2_final = ev["final_text"].as_str().unwrap_or("").to_string();
                    break;
                }
                "turn_failed" => panic!("turn 2 failed: {ev}"),
                "eof" => break,
                _ => {}
            }
        }
        drop(pump2);

        assert_eq!(t2_final, "上一轮创建的提醒编号是 rem-99。");
        let bodies = captured_bodies.lock().unwrap();
        assert_eq!(bodies.len(), 5, "expected 4 steps in turn 1 + 1 step in turn 2");
        assert!(
            bodies[4].contains("rem-99"),
            "turn 2 request must carry turn 1 context, got: {}",
            bodies[4]
        );

        let win = crate::daemon::dispatch_command(
            &store,
            &suite,
            "load_conversation_projection_window_v1",
            &json!({ "conversation_id": "conv-long-e2e", "limit": 20 }),
        )
        .expect("projection window");
        let msgs = win["projection"]["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 4, "expected 4 persisted messages across 2 turns: {msgs:?}");
        assert_eq!(msgs[0]["id"], "usr-long-1");
        assert_eq!(msgs[1]["id"], "asst-long-1");
        assert_eq!(msgs[2]["id"], "usr-long-2");
        assert_eq!(msgs[3]["id"], "asst-long-2");
        let _ = srv_handle.join();
    }

    #[test]
    fn e2e_non_openai_protocols_anthropic_gemini_and_minimax_deepseek_mistral_tools() {
        // 1. Anthropic Messages SSE: thinking_delta + tool_use -> final answer
        {
            let (_dir, store, suite, ws) = test_env();
            let ant_sse1 = concat!(
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_a1\",\"model\":\"claude-sonnet-4\",\"usage\":{\"input_tokens\":50,\"output_tokens\":1}}}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"Check device location first.\"}}\n\n",
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"toolu_01\",\"name\":\"device_get_location\",\"input\":{}}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{\\\"accuracy\\\":\\\"city\\\"}\"}}\n\n",
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":1}\n\n",
                "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"},\"usage\":{\"output_tokens\":22}}\n\n",
                "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
            );
            let ant_sse2 = concat!(
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_a2\",\"model\":\"claude-sonnet-4\",\"usage\":{\"input_tokens\":90,\"output_tokens\":1}}}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"You are in Shanghai.\"}}\n\n",
                "event: content_block_stop\ndata: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                "event: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":10}}\n\n",
                "event: message_stop\ndata: {\"type\":\"message_stop\"}\n\n"
            );
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let addr = server.server_addr().to_ip().unwrap();
            let endpoint = format!("http://{addr}");
            let srv = std::thread::spawn(move || {
                for body in [ant_sse1, ant_sse2] {
                    let Ok(mut req) = server.recv() else { break };
                    let mut buf = String::new();
                    let _ = req.as_reader().read_to_string(&mut buf);
                    let resp = tiny_http::Response::from_string(body).with_header(
                        tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
                    );
                    let _ = req.respond(resp);
                }
            });

            let pump = CoreAgentTurnPump::start(
                store.clone(),
                Arc::clone(&suite),
                ws,
                &json!({
                    "conversation_id": "conv-ant-e2e",
                    "run_id": "run-ant-1",
                    "user_message_id": "usr-ant-1",
                    "assistant_message_id": "asst-ant-1",
                    "prompt": "Where am I?",
                    "mobile_safe_builtins": true,
                    "permission_profile": "allow_all",
                    "route": {
                        "protocol": "anthropic",
                        "endpoint": endpoint,
                        "api_key": "ant-key",
                        "model": "claude-sonnet-4",
                        "capabilities": { "toolCalls": true, "reasoning": true, "samplingParameters": true, "streamReasoning": true }
                    },
                    "device_tools": [{
                        "name": "device_get_location",
                        "description": "Get city",
                        "parameters": { "type": "object", "properties": { "accuracy": { "type": "string" } } },
                        "read_only": true,
                        "domain": "system"
                    }]
                }),
            )
            .expect("start anthropic pump");

            let mut reasoning = String::new();
            let mut final_text = String::new();
            let mut saw_tool = false;
            for _ in 0..160 {
                let ev = pump.poll(300);
                match ev["kind"].as_str().unwrap_or("") {
                    "reasoning_delta" => reasoning.push_str(ev["delta"].as_str().unwrap_or("")),
                    "device_tool_request" => {
                        assert_eq!(ev["tool_name"], "device_get_location");
                        saw_tool = true;
                        let _ = pump.respond(&json!({ "request_id": ev["request_id"], "is_error": false, "output": "Shanghai" }));
                    }
                    "turn_completed" => {
                        final_text = ev["final_text"].as_str().unwrap_or("").to_string();
                        break;
                    }
                    "turn_failed" => panic!("anthropic turn failed: {ev}"),
                    "eof" => break,
                    _ => {}
                }
            }
            assert!(saw_tool);
            assert_eq!(reasoning, "Check device location first.");
            assert_eq!(final_text, "You are in Shanghai.");
            let _ = srv.join();
        }

        // 2. Gemini SSE: thought + functionCall -> final answer
        {
            let (_dir, store, suite, ws) = test_env();
            let gem_sse1 = concat!(
                "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"thought\":true,\"text\":\"Need battery status.\"},{\"functionCall\":{\"name\":\"device_battery\",\"args\":{}}}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":25,\"candidatesTokenCount\":12}}\n\n"
            );
            let gem_sse2 = concat!(
                "data: {\"candidates\":[{\"content\":{\"role\":\"model\",\"parts\":[{\"text\":\"Battery is at 88%.\"}]},\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":40,\"candidatesTokenCount\":8}}\n\n"
            );
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let addr = server.server_addr().to_ip().unwrap();
            let endpoint = format!("http://{addr}/v1beta");
            let srv = std::thread::spawn(move || {
                for body in [gem_sse1, gem_sse2] {
                    let Ok(mut req) = server.recv() else { break };
                    let mut buf = String::new();
                    let _ = req.as_reader().read_to_string(&mut buf);
                    let resp = tiny_http::Response::from_string(body).with_header(
                        tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
                    );
                    let _ = req.respond(resp);
                }
            });

            let pump = CoreAgentTurnPump::start(
                store.clone(),
                Arc::clone(&suite),
                ws,
                &json!({
                    "conversation_id": "conv-gem-e2e",
                    "run_id": "run-gem-1",
                    "user_message_id": "usr-gem-1",
                    "assistant_message_id": "asst-gem-1",
                    "prompt": "Check battery",
                    "mobile_safe_builtins": true,
                    "permission_profile": "allow_all",
                    "route": {
                        "protocol": "gemini",
                        "endpoint": endpoint,
                        "api_key": "gem-key",
                        "model": "gemini-2.5-flash",
                        "capabilities": { "toolCalls": true, "reasoning": true, "samplingParameters": true, "streamReasoning": true }
                    },
                    "device_tools": [{
                        "name": "device_battery",
                        "description": "Read battery percentage",
                        "parameters": { "type": "object", "properties": {} },
                        "read_only": true,
                        "domain": "system"
                    }]
                }),
            )
            .expect("start gemini pump");

            let mut reasoning = String::new();
            let mut final_text = String::new();
            let mut saw_tool = false;
            for _ in 0..160 {
                let ev = pump.poll(300);
                match ev["kind"].as_str().unwrap_or("") {
                    "reasoning_delta" => reasoning.push_str(ev["delta"].as_str().unwrap_or("")),
                    "device_tool_request" => {
                        assert_eq!(ev["tool_name"], "device_battery");
                        saw_tool = true;
                        let _ = pump.respond(&json!({ "request_id": ev["request_id"], "is_error": false, "output": { "percent": 88 } }));
                    }
                    "turn_completed" => {
                        final_text = ev["final_text"].as_str().unwrap_or("").to_string();
                        break;
                    }
                    "turn_failed" => panic!("gemini turn failed: {ev}"),
                    "eof" => break,
                    _ => {}
                }
            }
            assert!(saw_tool);
            assert_eq!(reasoning, "Need battery status.");
            assert_eq!(final_text, "Battery is at 88%.");
            let _ = srv.join();
        }

        // 3. Approval denial + request_user_input (user_question) recovery E2E
        {
            let (_dir, store, suite, ws) = test_env();
            let sse1 = concat!(
                "data: {\"id\":\"q-1\",\"model\":\"minimax\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"<minimax:tool_call><invoke name=\\\"device_delete_note\\\"><parameter name=\\\"id\\\">n-1</parameter></invoke></minimax:tool_call>\"},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"q-1\",\"model\":\"minimax\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            let sse2 = concat!(
                "data: {\"id\":\"q-2\",\"model\":\"minimax\",\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_ask\",\"type\":\"function\",\"function\":{\"name\":\"request_user_input\",\"arguments\":\"{\\\"question\\\":\\\"是否改为归档？\\\",\\\"options\\\":[\\\"归档\\\",\\\"保留\\\"]}\"}}]},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"q-2\",\"model\":\"minimax\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            let sse3 = concat!(
                "data: {\"id\":\"q-3\",\"model\":\"minimax\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"好的，已按你的选择保留该笔记。\"},\"finish_reason\":null}]}\n\n",
                "data: {\"id\":\"q-3\",\"model\":\"minimax\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
                "data: [DONE]\n\n"
            );
            let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
            let addr = server.server_addr().to_ip().unwrap();
            let endpoint = format!("http://{addr}/v1");
            let srv = std::thread::spawn(move || {
                for body in [sse1, sse2, sse3] {
                    let Ok(mut req) = server.recv() else { break };
                    let mut buf = String::new();
                    let _ = req.as_reader().read_to_string(&mut buf);
                    let resp = tiny_http::Response::from_string(body).with_header(
                        tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
                    );
                    let _ = req.respond(resp);
                }
            });

            let pump = CoreAgentTurnPump::start(
                store.clone(),
                Arc::clone(&suite),
                ws,
                &json!({
                    "conversation_id": "conv-deny-ask-e2e",
                    "run_id": "run-da-1",
                    "user_message_id": "usr-da-1",
                    "assistant_message_id": "asst-da-1",
                    "prompt": "删掉笔记 n-1",
                    "mobile_safe_builtins": true,
                    "permission_profile": "cautious",
                    "route": {
                        "protocol": "openai_chat",
                        "endpoint": endpoint,
                        "api_key": "mm-key",
                        "model": "minimax-m1",
                        "capabilities": { "toolCalls": true, "reasoning": true, "samplingParameters": true, "streamReasoning": true }
                    },
                    "device_tools": [{
                        "name": "device_delete_note",
                        "description": "Delete a note",
                        "parameters": { "type": "object", "properties": { "id": { "type": "string" } }, "required": ["id"] },
                        "read_only": false,
                        "domain": "process"
                    }]
                }),
            )
            .expect("start deny+ask pump");

            let mut saw_deny = false;
            let mut saw_question = false;
            let mut streamed = String::new();
            let mut final_text = String::new();
            for _ in 0..200 {
                let ev = pump.poll(300);
                match ev["kind"].as_str().unwrap_or("") {
                    "text_delta" => streamed.push_str(ev["delta"].as_str().unwrap_or("")),
                    "approval_request" => {
                        assert_eq!(ev["tool"], "device_delete_note");
                        saw_deny = true;
                        let _ = pump.respond(&json!({ "request_id": ev["request_id"], "approved": false }));
                    }
                    "user_question" => {
                        assert_eq!(ev["question"], "是否改为归档？");
                        saw_question = true;
                        let _ = pump.respond(&json!({ "request_id": ev["request_id"], "answer": "保留" }));
                    }
                    "device_tool_request" => panic!("denied tool must never execute!"),
                    "turn_completed" => {
                        final_text = ev["final_text"].as_str().unwrap_or("").to_string();
                        break;
                    }
                    "turn_failed" => panic!("deny+ask turn failed: {ev}"),
                    "eof" => break,
                    _ => {}
                }
            }
            assert!(saw_deny, "must request approval for destructive tool");
            assert!(saw_question, "must surface user_question callback");
            assert!(!streamed.contains("<minimax:tool_call>"), "minimax markup leaked: {streamed}");
            assert_eq!(final_text, "好的，已按你的选择保留该笔记。");
            let _ = srv.join();
        }
    }

    /// 105-step endurance & all-tool coverage E2E test:
    /// Exercises EVERY registered tool (builtin + module + planning + OS device tools),
    /// cycles across all 7 tool-call formats + 3 inline thinking tags over real HTTP SSE,
    /// triggers real workspace/SQLite/journal operations across 105 steps, and verifies
    /// zero markup leaks, zero crashes, and clean SQLite projection & terminal seal.
    #[test]
    fn e2e_hundred_plus_steps_all_tools_endurance_and_compaction() {
        let (_dir, store, suite, ws) = test_env();

        // Prepare a real workspace file & git repo so file/code/search/git tools succeed cleanly.
        std::fs::write(ws.join("hello.rs"), "pub fn greet() -> &'static str {\n    \"hello\"\n}\n")
            .unwrap();
        std::fs::write(ws.join("notes.md"), "# Notes\nInitial line.\n").unwrap();

        // Enumerate EVERY registered tool in CoreAgentTurnPump (builtins + modules + planning + device).
        let mut probe_reg = ToolRegistry::with_builtin_tools();
        suite.register_tools(&mut probe_reg);
        let probe_plan = Arc::new(PlanningState::default());
        register_planning_tools(store.clone(), &probe_plan, &mut probe_reg);
        let mut all_tool_names: Vec<String> = probe_reg
            .all_specs()
            .into_iter()
            .map(|s| s.schema.name)
            .collect();
        all_tool_names.sort();
        all_tool_names.dedup();
        let total_builtin_tools = all_tool_names.len();
        assert!(
            total_builtin_tools >= 30,
            "expected at least 30 registered tools, got {total_builtin_tools}: {all_tool_names:?}"
        );

        // Add 2 OS-native device tools to the coverage list.
        let device_tool_names = vec![
            "device_calendar_list".to_string(),
            "device_get_location".to_string(),
        ];
        let mut every_tool = all_tool_names.clone();
        every_tool.extend(device_tool_names.clone());

        // Helper: realistic arguments per tool name so real execution exercises each tool meaningfully.
        let args_for_tool = |name: &str, step: usize| -> Value {
            match name {
                "read_file" => json!({"path": "hello.rs"}),
                "write_file" => json!({"path": format!("gen_{step}.txt"), "content": format!("step {step}\n")}),
                "edit_file" => json!({"path": "notes.md", "old_string": "Initial line.", "new_string": "Initial line."}),
                "multi_edit_file" => json!({"path": "notes.md", "edits": [{"old_string": "Initial line.", "new_string": "Initial line."}]}),
                "append_file" => json!({"path": "notes.md", "content": format!("Line from step {step}\n")}),
                "move_file" => json!({"from": format!("gen_{step}.txt"), "to": format!("moved_{step}.txt")}),
                "delete_file" => json!({"path": format!("nonexistent_{step}.txt")}),
                "apply_patch" => json!({"patch": ""}),
                "file_outline" => json!({"path": "hello.rs"}),
                "read_many_files" => json!({"paths": ["hello.rs", "notes.md"]}),
                "notebook" => json!({"action": "read", "path": "missing.ipynb"}),
                "repo_map" => json!({"max_files": 5}),
                "workspace_checkpoint" => json!({"action": "list"}),
                "list_dir" => json!({"path": "."}),
                "glob" => json!({"pattern": "*.rs"}),
                "grep" => json!({"pattern": "greet", "path": "."}),
                "workspace_status" => json!({}),
                "set_workspace" => json!({"path": ws.display().to_string()}),
                "tool_search" => json!({"query": format!("file {step}")}),
                "tool_output" => json!({"output_id": format!("missing-{step}")}),
                "bash" => json!({"command": format!("echo step-{step}")}),
                "bash_control" => json!({"action": "list"}),
                "pty_exec" => json!({"action": "list"}),
                "git" => json!({"action": "status"}),
                "code_exec" => json!({"code": format!("1 + {step}")}),
                "web_fetch" => json!({"url": "http://127.0.0.1:1/blocked"}),
                "web_search" => json!({"query": format!("rust {step}"), "max_results": 2}),
                "browser" => json!({"action": "status"}),
                "computer" => json!({"action": "status"}),
                "lsp" => json!({"action": "status"}),
                "update_agent_todos" => json!({"todos": [{"id": format!("t-{step}"), "content": format!("Step {step}"), "status": "completed"}]}),
                "propose_agent_plan" => json!({"title": format!("Plan {step}"), "steps": ["Step A"]}),
                "request_user_input" => json!({"question": format!("Confirm step {step}?"), "options": ["yes", "no"]}),
                "device_calendar_list" => json!({"days": (step % 7) + 1}),
                "device_get_location" => json!({"accuracy": "city"}),
                // Module tools (memory, code_memory, skills, goals, data_sources, rooms, automations, local_models, a2ui)
                _ if name.starts_with("memory") => json!({"action": "list", "query": format!("q{step}"), "content": format!("fact {step}")}),
                _ if name.starts_with("code_memory") => json!({"action": "list", "query": format!("sym{step}")}),
                _ if name.starts_with("skill") => json!({"action": "list"}),
                _ if name.starts_with("goal") => json!({"action": "list"}),
                _ if name.starts_with("data_source") => json!({"action": "list"}),
                _ if name.starts_with("room") => json!({"action": "list"}),
                _ if name.starts_with("automation") => json!({"action": "list"}),
                _ if name.starts_with("local_model") => json!({"action": "list"}),
                _ => json!({"action": "list"}),
            }
        };

        // Build 105 tool-calling SSE steps + 1 final answer step = 106 LLM steps!
        // First pass covers EVERY SINGLE registered tool; remaining steps cycle across
        // all tools and all 7 wire formats + 3 thinking tag styles.
        const TOTAL_TOOL_STEPS: usize = 105;
        let mut sse_responses: Vec<String> = Vec::with_capacity(TOTAL_TOOL_STEPS + 1);
        for step in 0..TOTAL_TOOL_STEPS {
            let tool_name = &every_tool[step % every_tool.len()];
            let args = args_for_tool(tool_name, step);
            let args_json_str = serde_json::to_string(&args).unwrap();

            // Cycle across native tool_calls and inline formats (GLM, Qwen3, MiniMax, Anthropic, DeepSeek, Mistral).
            let sse = match step % 7 {
                0 => {
                    // Native OpenAI Chat tool_calls
                    let tc_chunk = json!({
                        "id": format!("endur-{step}"),
                        "model": "endurance-model",
                        "choices": [{
                            "index": 0,
                            "delta": {
                                "tool_calls": [{
                                    "index": 0,
                                    "id": format!("call_e_{step}"),
                                    "type": "function",
                                    "function": {
                                        "name": tool_name,
                                        "arguments": args_json_str
                                    }
                                }]
                            },
                            "finish_reason": null
                        }]
                    });
                    let end_chunk = json!({
                        "id": format!("endur-{step}"),
                        "model": "endurance-model",
                        "choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}],
                        "usage": {"prompt_tokens": 50 + step, "completion_tokens": 15, "total_tokens": 65 + step}
                    });
                    format!("data: {tc_chunk}\n\ndata: {end_chunk}\n\ndata: [DONE]\n\n")
                }
                1 => {
                    // GLM <think> + <tool_call>NAME<arg_key>...
                    let mut xml = format!("<think>Step {step} reasoning</think><tool_call>{tool_name}");
                    if let Some(map) = args.as_object() {
                        for (k, v) in map {
                            let v_str = match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            };
                            xml.push_str(&format!("<arg_key>{k}</arg_key><arg_value>{v_str}</arg_value>"));
                        }
                    }
                    xml.push_str("</tool_call>");
                    let c1 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {"content": xml}, "finish_reason": null}]});
                    let c2 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
                    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
                }
                2 => {
                    // Qwen3 <thought> + <tool_call><function=NAME><parameter=K>V</parameter></function></tool_call>
                    let mut xml = format!("<thought>Qwen step {step}</thought><tool_call><function={tool_name}>");
                    if let Some(map) = args.as_object() {
                        for (k, v) in map {
                            let v_str = match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            };
                            xml.push_str(&format!("<parameter={k}>{v_str}</parameter>"));
                        }
                    }
                    xml.push_str("</function></tool_call>");
                    let c1 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {"content": xml}, "finish_reason": null}]});
                    let c2 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
                    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
                }
                3 => {
                    // MiniMax <minimax:tool_call><invoke name="...">
                    let mut xml = format!("<reasoning>MiniMax step {step}</reasoning><minimax:tool_call><invoke name=\"{tool_name}\">");
                    if let Some(map) = args.as_object() {
                        for (k, v) in map {
                            let v_str = match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            };
                            xml.push_str(&format!("<parameter name=\"{k}\">{v_str}</parameter>"));
                        }
                    }
                    xml.push_str("</invoke></minimax:tool_call>");
                    let c1 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {"content": xml}, "finish_reason": null}]});
                    let c2 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
                    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
                }
                4 => {
                    // Anthropic-style <function_calls><invoke name="...">
                    let mut xml = format!("<function_calls><invoke name=\"{tool_name}\">");
                    if let Some(map) = args.as_object() {
                        for (k, v) in map {
                            let v_str = match v {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            };
                            xml.push_str(&format!("<parameter name=\"{k}\">{v_str}</parameter>"));
                        }
                    }
                    xml.push_str("</invoke></function_calls>");
                    let c1 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {"content": xml}, "finish_reason": null}]});
                    let c2 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
                    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
                }
                5 => {
                    // DeepSeek V3/R1 full-width delimiter format
                    let xml = format!(
                        "<｜tool▁calls▁begin｜><｜tool▁call▁begin｜>function<｜tool▁sep｜>{tool_name}\n```json\n{args_json_str}\n```<｜tool▁call▁end｜><｜tool▁calls▁end｜>"
                    );
                    let c1 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {"content": xml}, "finish_reason": null}]});
                    let c2 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
                    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
                }
                _ => {
                    // Mistral [TOOL_CALLS][...]
                    let payload = json!([{"name": tool_name, "arguments": args}]);
                    let xml = format!("[TOOL_CALLS]{payload}");
                    let c1 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {"content": xml}, "finish_reason": null}]});
                    let c2 = json!({"id": format!("endur-{step}"), "model": "endurance-model", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]});
                    format!("data: {c1}\n\ndata: {c2}\n\ndata: [DONE]\n\n")
                }
            };
            sse_responses.push(sse);
        }
        // Final step (step 106): clean completion answer
        let final_c1 = json!({"id": "endur-final", "model": "endurance-model", "choices": [{"index": 0, "delta": {"content": "105步全工具长任务压测完成。"}, "finish_reason": null}]});
        let final_c2 = json!({"id": "endur-final", "model": "endurance-model", "choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 500, "completion_tokens": 20, "total_tokens": 520}});
        sse_responses.push(format!("data: {final_c1}\n\ndata: {final_c2}\n\ndata: [DONE]\n\n"));

        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let endpoint = format!("http://{addr}/v1");
        let compaction_llm_calls = Arc::new(AtomicUsize::new(0));
        let comp_srv = Arc::clone(&compaction_llm_calls);
        let srv_handle = std::thread::spawn(move || {
            let mut idx = 0usize;
            while idx < sse_responses.len() {
                let Ok(mut req) = server.recv() else { break };
                let mut req_body = String::new();
                let _ = req.as_reader().read_to_string(&mut req_body);
                // Tier-2 compaction calls the LLM non-streaming to summarize old turns.
                let is_compaction_req = req_body.contains("\"stream\":false")
                    || req_body.contains("compact")
                    && !req_body.contains("执行105步全工具长任务压测");
                if is_compaction_req {
                    comp_srv.fetch_add(1, Ordering::SeqCst);
                    let summary_json = json!({
                        "id": "comp-summary",
                        "model": "endurance-model",
                        "choices": [{
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "Working summary: prior endurance steps completed cleanly."
                            },
                            "finish_reason": "stop"
                        }],
                        "usage": {"prompt_tokens": 200, "completion_tokens": 20}
                    });
                    let resp = tiny_http::Response::from_string(summary_json.to_string()).with_header(
                        tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                    );
                    let _ = req.respond(resp);
                    continue;
                }
                let body = sse_responses[idx].clone();
                idx += 1;
                let resp = tiny_http::Response::from_string(body).with_header(
                    tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
                );
                let _ = req.respond(resp);
            }
        });

        let pump = CoreAgentTurnPump::start(
            store.clone(),
            Arc::clone(&suite),
            ws,
            &json!({
                "conversation_id": "conv-105-steps-e2e",
                "run_id": "run-105-1",
                "user_message_id": "usr-105-1",
                "assistant_message_id": "asst-105-1",
                "prompt": "执行105步全工具长任务压测",
                "mobile_safe_builtins": false,
                "publish_live_journal": true,
                "persist_user_message": true,
                "permission_profile": "allow_all",
                "max_steps": 140,
                "route": {
                    "protocol": "openai_chat",
                    "endpoint": endpoint,
                    "api_key": "endur-key",
                    "model": "endurance-model",
                    "context_window": 16384,
                    "capabilities": {
                        "toolCalls": true,
                        "reasoning": true,
                        "samplingParameters": true,
                        "streamReasoning": true
                    }
                },
                "device_tools": [
                    {
                        "name": "device_calendar_list",
                        "description": "List calendar events",
                        "parameters": { "type": "object", "properties": { "days": { "type": "integer" } } },
                        "read_only": true,
                        "domain": "system"
                    },
                    {
                        "name": "device_get_location",
                        "description": "Get device location",
                        "parameters": { "type": "object", "properties": { "accuracy": { "type": "string" } } },
                        "read_only": true,
                        "domain": "system"
                    }
                ]
            }),
        )
        .expect("start 105-step endurance pump");

        let mut invoked_tools: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        let mut finished_tool_count: usize = 0;
        let mut compacted_events: usize = 0;
        let mut streamed_text = String::new();
        let mut streamed_reasoning = String::new();
        let mut final_text = String::new();
        let mut completed_steps: usize = 0;

        for _ in 0..20_000 {
            let ev = pump.poll(500);
            match ev["kind"].as_str().unwrap_or("") {
                "text_delta" => streamed_text.push_str(ev["delta"].as_str().unwrap_or("")),
                "reasoning_delta" => streamed_reasoning.push_str(ev["delta"].as_str().unwrap_or("")),
                "compacted" => {
                    compacted_events += 1;
                }
                "tool_started" => {
                    if let Some(n) = ev["name"].as_str() {
                        invoked_tools.insert(n.to_string());
                    }
                }
                "tool_finished" => {
                    finished_tool_count += 1;
                }
                "device_tool_request" => {
                    let ack = pump.respond(&json!({
                        "request_id": ev["request_id"],
                        "is_error": false,
                        "output": { "ok": true, "tool": ev["tool_name"] }
                    }));
                    assert_eq!(ack["ok"], true);
                }
                "approval_request" => {
                    let ack = pump.respond(&json!({
                        "request_id": ev["request_id"],
                        "approved": true
                    }));
                    assert_eq!(ack["ok"], true);
                }
                "user_question" => {
                    let ack = pump.respond(&json!({
                        "request_id": ev["request_id"],
                        "answer": "yes"
                    }));
                    assert_eq!(ack["ok"], true);
                }
                "turn_completed" => {
                    completed_steps = ev["steps"].as_u64().unwrap_or(0) as usize;
                    final_text = ev["final_text"].as_str().unwrap_or("").to_string();
                    break;
                }
                "turn_failed" => panic!("105-step endurance turn failed at {finished_tool_count} tools: {ev}"),
                "eof" => break,
                _ => {}
            }
        }
        drop(pump);

        assert!(
            completed_steps >= 106,
            "expected >= 106 steps (105 tool steps + 1 final), got {completed_steps} (finished tools: {finished_tool_count})"
        );
        assert!(
            finished_tool_count >= 105,
            "expected >= 105 tool executions, got {finished_tool_count}"
        );
        // Assert EVERY SINGLE registered tool (builtin + module + planning + device) was invoked!
        let missing: Vec<&String> = every_tool
            .iter()
            .filter(|t| !invoked_tools.contains(*t))
            .collect();
        assert!(
            missing.is_empty(),
            "not all registered tools were invoked! missing={missing:?} (invoked={}/{})",
            invoked_tools.len(),
            every_tool.len()
        );
        // Zero raw markup leakage across all 105 steps and all 7 wire formats!
        for forbidden in [
            "<tool_call>",
            "<arg_key>",
            "<minimax:tool_call>",
            "<function_calls>",
            "<｜tool▁call▁begin｜>",
            "[TOOL_CALLS]",
            "<think>",
            "<thought>",
            "<reasoning>",
        ] {
            assert!(
                !streamed_text.contains(forbidden),
                "raw markup '{forbidden}' leaked into streamed_text!"
            );
            assert!(
                !final_text.contains(forbidden),
                "raw markup '{forbidden}' leaked into final_text!"
            );
        }
        assert!(!streamed_reasoning.is_empty(), "inline thinking tags must route to reasoning_delta");
        assert!(final_text.contains("105步全工具长任务压测完成。"), "final_text: {final_text}");

        // Verify SQLite projection window & terminal seal stay intact after 105+ steps!
        let win = crate::daemon::dispatch_command(
            &store,
            &suite,
            "load_conversation_projection_window_v1",
            &json!({ "conversation_id": "conv-105-steps-e2e", "limit": 20 }),
        )
        .expect("projection window after 105 steps");
        let msgs = win["projection"]["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["id"], "usr-105-1");
        assert_eq!(msgs[1]["id"], "asst-105-1");
        assert!(
            store
                .get_kv("run_terminal_seal:conv-105-steps-e2e:run-105-1")
                .unwrap()
                .is_some(),
            "terminal seal must exist after 105-step run"
        );
        assert!(
            compacted_events >= 1,
            "expected automatic compaction to fire during 105-step run (compacted_events={compacted_events}, llm_compaction_calls={})",
            compaction_llm_calls.load(Ordering::SeqCst)
        );
        let _ = srv_handle.join();
    }
}
