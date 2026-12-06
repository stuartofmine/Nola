// SPDX-License-Identifier: Apache-2.0
//! Shared crate-internal unit-test fixtures, builders, and mock callers for `nola-engine`.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use nola_llm::{CallParams, LlmError};
use nola_store::Store;
use nola_tools::{SandboxMode, ToolContext, ToolRegistry};
use nola_types::{
    CapabilityDomain, FrozenSystemBlock, HistoryMessage, HostCapabilities, ModelCapabilities,
    ModelProtocol, ModelRouteConfig, ModelStopReason, ModelStreamDelta, ModelToolCall,
    NormalizedModelResponse, PermissionAction, PermissionProfile, PermissionRule, RuleScope,
    Session, StructuredModelRequest, TokenUsage, ToolModelPayload, ToolSchema, ToolSpec, ToolTier,
};
use serde_json::{json, Value};
use tempfile::TempDir;

use crate::{
    AgentEngine, AgentRunConfig, EffectivePolicy, ForceToolSet, HookRunner, ModelCaller,
};

pub(crate) struct TestEnv {
    pub(crate) dir: TempDir,
    pub(crate) store: Store,
    pub(crate) ctx: ToolContext,
}

impl TestEnv {
    pub(crate) fn new() -> Self {
        Self::with_profile(PermissionProfile::AllowAll)
    }

    pub(crate) fn with_profile(profile: PermissionProfile) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let ctx = test_ctx(dir.path(), profile);
        Self { dir, store, ctx }
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn engine(&self, caller: Arc<dyn ModelCaller>) -> AgentEngine {
        AgentEngine::new(
            self.store.clone(),
            Arc::new(ToolRegistry::with_builtin_tools()),
            caller,
        )
    }
}

pub(crate) fn test_ctx(path: &Path, profile: PermissionProfile) -> ToolContext {
    let mut ctx = ToolContext::new(path);
    ctx.sandbox_mode = SandboxMode::Disabled;
    ctx.permission_profile = profile;
    ctx
}

pub(crate) fn mock_route(protocol: ModelProtocol) -> ModelRouteConfig {
    ModelRouteConfig {
        connection_id: "mock".into(),
        endpoint: "http://127.0.0.1:8081".into(),
        protocol,
        model: "mock-qwen3".into(),
        api_key: "k".into(),
        context_window: 128_000,
        compact_threshold_tokens: None,
        max_output_tokens: Some(16_384),
        temperature: Some(0.1),
        top_p: None,
        top_k: None,
        capabilities: ModelCapabilities::default(),
        reasoning_effort: None,
        prompt_cache_key: Some("k1".into()),
    }
}

pub(crate) fn policy_with(profile: PermissionProfile) -> EffectivePolicy {
    EffectivePolicy {
        profile,
        workspace_trusted: true,
        network_allowed: true,
        rules: Vec::new(),
        plan_mode: false,
    }
}

pub(crate) fn allow_all_policy() -> EffectivePolicy {
    policy_with(PermissionProfile::AllowAll)
}

pub(crate) fn cautious_policy() -> EffectivePolicy {
    policy_with(PermissionProfile::Cautious)
}

pub(crate) fn perm_rule(
    scope: RuleScope,
    action: PermissionAction,
    tool_pattern: &str,
    resource_pattern: Option<&str>,
) -> PermissionRule {
    PermissionRule {
        scope,
        action,
        tool_pattern: tool_pattern.into(),
        resource_pattern: resource_pattern.map(Into::into),
    }
}

pub(crate) fn default_run_config(session_id: Option<&str>) -> AgentRunConfig {
    test_run_config(session_id, mock_route(ModelProtocol::OpenAiChat), allow_all_policy())
}

pub(crate) fn test_run_config(
    session_id: Option<&str>,
    route: ModelRouteConfig,
    policy: EffectivePolicy,
) -> AgentRunConfig {
    AgentRunConfig {
        session_id: session_id.map(Into::into),
        resume: false,
        route,
        frozen_system_blocks: vec![FrozenSystemBlock {
            id: "sys".into(),
            text: "System".into(),
        }],
        host_capabilities: HostCapabilities {
            interactive_user_input: false,
            network_allowed: true,
        },
        policy,
        hooks: HookRunner::default(),
        approval: None,
        max_steps: 10,
        force_tool_set: ForceToolSet::Auto,
        stream: false,
        json_schema: None,
        cancel: Arc::new(AtomicBool::new(false)),
        auto_recall_memory: false,
        inbox: None,
    }
}

pub(crate) fn tool_call(call_id: &str, name: &str, arguments: Value) -> ModelToolCall {
    ModelToolCall {
        call_id: call_id.into(),
        name: name.into(),
        arguments,
    }
}

pub(crate) fn text_response(id: &str, content: impl Into<String>) -> NormalizedModelResponse {
    NormalizedModelResponse {
        response_id: Some(id.into()),
        response_model: Some("mock".into()),
        content: content.into(),
        reasoning: None,
        tool_calls: Vec::new(),
        stop_reason: ModelStopReason::Stop,
        usage: TokenUsage::default(),
        continuation: None,
    }
}

pub(crate) fn tool_response(id: &str, tool_calls: Vec<ModelToolCall>) -> NormalizedModelResponse {
    text_and_tools_response(id, "", tool_calls)
}

pub(crate) fn text_and_tools_response(
    id: &str,
    content: impl Into<String>,
    tool_calls: Vec<ModelToolCall>,
) -> NormalizedModelResponse {
    NormalizedModelResponse {
        response_id: Some(id.into()),
        response_model: Some("mock".into()),
        content: content.into(),
        reasoning: None,
        tool_calls,
        stop_reason: ModelStopReason::ToolCalls,
        usage: TokenUsage::default(),
        continuation: None,
    }
}

pub(crate) fn user_msg(content: impl Into<String>) -> HistoryMessage {
    HistoryMessage::User {
        content: content.into(),
        media: Vec::new(),
    }
}

pub(crate) fn assistant_msg(
    content: impl Into<String>,
    tool_calls: Vec<ModelToolCall>,
) -> HistoryMessage {
    HistoryMessage::Assistant {
        content: content.into(),
        reasoning: None,
        tool_calls,
        continuation: None,
    }
}

pub(crate) fn tool_msg(call_id: &str, name: &str, payload: ToolModelPayload) -> HistoryMessage {
    HistoryMessage::Tool {
        call_id: call_id.into(),
        tool_name: name.into(),
        payload,
        is_error: false,
        media: Vec::new(),
    }
}

pub(crate) fn tool_text_msg(
    call_id: &str,
    name: &str,
    text: impl Into<String>,
) -> HistoryMessage {
    tool_msg(call_id, name, ToolModelPayload::text(text.into()))
}

pub(crate) fn make_tool_spec(name: &str, domain: CapabilityDomain, read_only: bool) -> ToolSpec {
    ToolSpec {
        schema: ToolSchema {
            name: name.into(),
            description: name.into(),
            parameters: json!({"type": "object"}),
        },
        tier: ToolTier::Core,
        domain,
        read_only,
    }
}

pub(crate) fn seed_session(store: &Store, sid: &str, title: &str, workspace_root: &Path) {
    store
        .upsert_session(&Session {
            id: sid.into(),
            title: title.into(),
            workspace_root: workspace_root.display().to_string(),
            model_connection: None,
            model_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .unwrap();
}

pub(crate) struct ScriptedCaller {
    pub(crate) captured: Mutex<Vec<StructuredModelRequest>>,
    pub(crate) responses: Mutex<VecDeque<NormalizedModelResponse>>,
    emit_stream_deltas: bool,
}

impl ScriptedCaller {
    pub(crate) fn new(responses: Vec<NormalizedModelResponse>) -> Self {
        Self {
            captured: Mutex::new(Vec::new()),
            responses: Mutex::new(VecDeque::from(responses)),
            emit_stream_deltas: false,
        }
    }

    pub(crate) fn streaming(responses: Vec<NormalizedModelResponse>) -> Self {
        Self {
            captured: Mutex::new(Vec::new()),
            responses: Mutex::new(VecDeque::from(responses)),
            emit_stream_deltas: true,
        }
    }
}

impl ModelCaller for ScriptedCaller {
    fn call(
        &self,
        _route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        self.captured.lock().unwrap().push(req.clone());
        let resp = self
            .responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| text_response("r_done", "Done."));
        if self.emit_stream_deltas && stream && !resp.content.is_empty() {
            on_delta(ModelStreamDelta::Text(resp.content.clone()));
        }
        Ok(resp)
    }
}

struct FnCaller<F>(F);

impl<F> ModelCaller for FnCaller<F>
where
    F: Fn(
            &ModelRouteConfig,
            &StructuredModelRequest,
            bool,
            &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError>
        + Send
        + Sync,
{
    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        (self.0)(route, req, stream, on_delta)
    }
}

pub(crate) fn fn_caller<F>(f: F) -> Arc<dyn ModelCaller>
where
    F: Fn(
            &ModelRouteConfig,
            &StructuredModelRequest,
            bool,
            &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError>
        + Send
        + Sync
        + 'static,
{
    Arc::new(FnCaller(f))
}

struct CancellableFnCaller<F>(F);

impl<F> ModelCaller for CancellableFnCaller<F>
where
    F: Fn(
            &ModelRouteConfig,
            &StructuredModelRequest,
            &CallParams,
            bool,
            &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError>
        + Send
        + Sync,
{
    fn call(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        (self.0)(route, req, &CallParams::default(), stream, on_delta)
    }

    fn call_cancellable(
        &self,
        route: &ModelRouteConfig,
        req: &StructuredModelRequest,
        params: &CallParams,
        stream: bool,
        on_delta: &mut dyn FnMut(ModelStreamDelta),
    ) -> Result<NormalizedModelResponse, LlmError> {
        (self.0)(route, req, params, stream, on_delta)
    }
}

pub(crate) fn cancellable_fn_caller<F>(f: F) -> Arc<dyn ModelCaller>
where
    F: Fn(
            &ModelRouteConfig,
            &StructuredModelRequest,
            &CallParams,
            bool,
            &mut dyn FnMut(ModelStreamDelta),
        ) -> Result<NormalizedModelResponse, LlmError>
        + Send
        + Sync
        + 'static,
{
    Arc::new(CancellableFnCaller(f))
}
