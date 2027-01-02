// SPDX-License-Identifier: AGPL-3.0-only
//! All Nola v2 business modules implemented once cleanly on top of `nola-store`
//! (`module_records` + FTS5 `memory_items`) and exposed both as Rust services
//! (for CLI/Web/Daemon) and as `ToolTier::Deferred` tools in `ToolRegistry`.
//!
//! Retained business modules:
//! - Skills (`SKILL.md` discovery + tail-injected `skill_load`)
//! - Memory & Code-Memory (FTS5 long-term memory + repo index)
//! - Goals & SOPs
//! - AgentRoom, ExpertPeer & Subagents
//! - DataSources
//! - Automations & MessagingChannels
//! - LocalModels / Acquisition & Plugins

pub mod a2ui;
mod a2ui_chart;
pub mod a2ui_text;
pub mod automations_messaging;
pub mod bots;
pub mod code_memory;
pub mod command_lists;
pub mod custom_tools;
pub mod expert_roles;
pub mod data_sources;
pub mod imap_source;
pub mod intelligent_ui;
#[cfg(target_os = "ios")]
pub mod ios_workspace;
pub mod source_access;
pub mod handoff;
pub mod goal_worker;
pub mod goals_sops;
pub mod im_gateway;
pub mod local_models_plugins;
pub mod memory;
pub mod messaging_format;
pub mod notifications;
pub mod rooms_peers;
pub mod scheduler;
pub mod tool_policy;
pub mod skills;
pub(crate) mod tool_helpers;
pub mod updater;

pub use automations_messaging::{
    build_outbound_webhook_payload, handle_inbound_webhook_turn, hmac_sha256,
    parse_inbound_webhook_payload, send_channel_message, sign_dingtalk_webhook_url,
    verify_inbound_webhook_token,
};
pub use data_sources::{
    index_data_source, list_data_source_usage, record_data_source_usage, split_text_into_chunks,
    test_data_source_connection, DocumentSearchTool,
};
pub use goal_worker::{retry_backoff_ms, spawn_background_goal_worker, GoalWorker};
pub use goals_sops::{
    GoalCompleteTool, GoalRecord as ExtendedGoalRecord, SopRunRecord, SopRunUpdateTool,
    SopStepProgress,
};
pub use local_models_plugins::{
    active_desktop_plugin_pages, available_llama_cpp_variants, available_llama_cpp_variants_for,
    cancel_managed_engine_setup, current_engine_setup_status, effective_default_local_context,
    effective_mcp_servers, effective_min_local_context, install_plugin_package,
    list_harness_plugins, list_plugin_model_providers, list_plugin_pages,
    PluginModelEntrySpec, PluginModelProviderSpec,
    managed_engine_runtime_dir, patch_plugin_page_sidebar, plugin_storage_delete,
    plugin_storage_get, plugin_storage_set, probe_engine_status, probe_hardware,
    read_plugin_page_asset, read_plugin_page_document, recommend_local_models, recommend_local_models_for_source,
    recommend_vllm_models_for_source, reconcile_enabled_plugins, remove_managed_engine_runtime,
    run_engine_setup_with_opt_in_and_variant,
    search_hub_models, start_managed_engine_setup_async, test_plugin, EngineSetupState,
    LlamaRuntimeVariant, LocalModelProcessManager, ManagedEngineSetupManager,
    ModelDownloadManager, ModelDownloadPlan, ModelDownloadState, PluginRuntimeSummary,
    DEFAULT_LOCAL_CONTEXT_TOKENS, MIN_LOCAL_CONTEXT_TOKENS,
};
pub use memory::{
    load_memory_metadata, save_memory_v2, search_memory_v2, ConversationRecallTool, MemoryKind,
    MemoryMetadata, MemoryOwner, MemoryProvenance, MemoryRecordV2, MemoryScope,
    MemorySearchFilter, MemorySensitivity, MemoryWorker,
};
pub use notifications::{
    clear_notifications, delete_notification, dispatch_notification,
    is_blocked_passive_source, list_notifications,
    load_notification_preferences, mark_notifications_read, normalize_locale,
    patch_notification_preferences, render_notification, report_client_focus,
    settle_notification, unread_notification_scopes,
    ClientFocusState, NotificationCandidate, NotificationPage,
    NotificationDispatchDecision, NotificationKind, NotificationPreferences, NotificationRecord,
    NotificationTier, QuietHoursConfig, RenderedNotification, TierPreferences,
};
pub use expert_roles::built_in_role_templates;
pub use rooms_peers::{
    attach_conversation, deactivate_participant,
    join_room, list_active_room_experts, parse_expert_mentions,
    rejoin_room, RoomRuntime,
};
pub use scheduler::{
    automation_stats_summary,
    AutomationScheduler,
};
pub use skills::{install_github_skill, search_github_skills, SkillSkipTool};
pub use updater::{
    check_for_update, current_update_target, download_update_package,
    UpdateCheckResult, UpdateManifest,
};

use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc, OnceLock};

use nola_engine::ModelCaller;
use nola_store::{Store, StoreError};
use nola_types::{FrozenSystemBlock, ModelRouteConfig};
use nola_tools::ToolRegistry;
use serde::de::DeserializeOwned;
use serde::Serialize;

/// Unified facade exposing every retained Nola business module over a single `Store`.
#[derive(Clone)]
pub struct ModulesSuite {
    pub store: Store,
    pub workspace_root: PathBuf,
    pub user_home: Option<PathBuf>,
    turn_claim: Option<handoff::ToolClaim>,
}

/// What the application gives to work that nobody watches, as it does to a chat. It lives above this crate.
pub struct FromApp {
    /// Adds the tools of the MCP servers that are on, for the session with this ID.
    pub server_tools: fn(&ModulesSuite, &mut ToolRegistry, &AtomicBool, &str),
    pub own_tools: fn(&Store, &mut ToolRegistry),
    /// What every chat in this folder is told.
    pub instructions: fn(&Store, &Path) -> Vec<FrozenSystemBlock>,
    /// What it is told about the person.
    pub standing_context: nola_engine::loop_runner::StandingContext,
    /// Puts the older messages of a chat into a summary.
    pub compact: fn(&Store, &str) -> Result<serde_json::Value, (&'static str, String)>,
    /// The default model. Its caller renews a sign-in when needed.
    pub model: fn(&Store) -> Option<(Arc<dyn ModelCaller>, ModelRouteConfig)>,
}
static FROM_APP: OnceLock<FromApp> = OnceLock::new();

/// The application calls this once.
pub fn bring_from_app(parts: FromApp) { let _ = FROM_APP.set(parts); }

pub(crate) fn compact(store: &Store, conversation: &str) -> Result<serde_json::Value, String> {
    match FROM_APP.get() {
        Some(app) => (app.compact)(store, conversation).map_err(|(_, message)| message),
        None => nola_engine::compact_session_now(store, None, None, conversation),
    }
}

pub(crate) fn default_model(store: &Store) -> Option<(Arc<dyn ModelCaller>, ModelRouteConfig)> {
    FROM_APP.get().and_then(|app| (app.model)(store))
}

impl ModulesSuite {
    pub fn new(store: Store, workspace_root: PathBuf, user_home: Option<PathBuf>) -> Self {
        Self {
            store,
            workspace_root,
            user_home,
            turn_claim: None,
        }
    }

    /// Bind tools to the originating request before scheduling a Host turn.
    pub fn with_handoff(mut self, claim: Option<handoff::ToolClaim>) -> Self {
        self.turn_claim = claim;
        self
    }

    /// Generic typed CRUD helper shared across all business modules (eliminates 10x boilerplate!).
    pub fn upsert_record<T: Serialize>(&self, kind: &str, id: &str, rec: &T) -> Result<(), StoreError> {
        self.store.put_module_record(kind, id, rec)
    }

    pub fn get_record<T: DeserializeOwned>(
        &self,
        kind: &str,
        id: &str,
    ) -> Result<Option<T>, StoreError> {
        self.store.get_module_record(kind, id)
    }

    pub fn list_records<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>, StoreError> {
        self.store.list_module_records(kind)
    }

    pub fn delete_record(&self, kind: &str, id: &str) -> Result<bool, StoreError> {
        if kind == local_models_plugins::KIND_PLUGIN {
            return local_models_plugins::remove_plugin_package(self, id);
        }
        self.store.delete_module_record(kind, id)
    }

    /// Common starting catalog. Callers still apply their own execution and UI restrictions.
    pub fn tool_registry(self: &Arc<Self>) -> ToolRegistry {
        let mut registry = ToolRegistry::with_builtin_tools();
        self.register_tools(&mut registry);
        registry
    }

    /// The tools of work that nobody watches. The servers' tools come apart, as they depend on its rules.
    pub(crate) fn unattended_tools(self: &Arc<Self>) -> ToolRegistry {
        let mut registry = self.tool_registry();
        if let Some(app) = FROM_APP.get() { (app.own_tools)(&self.store, &mut registry); }
        registry
    }

    /// The engine for work that the person asked for and nobody attends.
    pub(crate) fn unattended_engine(&self, registry: ToolRegistry, caller: Arc<dyn ModelCaller>) -> nola_engine::AgentEngine {
        let engine = nola_engine::AgentEngine::new(self.store.clone(), Arc::new(registry), caller);
        match FROM_APP.get() { Some(app) => engine.with_standing_context(app.standing_context), None => engine }
    }

    pub(crate) fn instructions(&self, workspace: &Path) -> Vec<FrozenSystemBlock> {
        FROM_APP.get().map(|app| (app.instructions)(&self.store, workspace)).unwrap_or_default()
    }

    /// Gives work that nobody attends the tools of MCP servers that its rules allow without a question.
    /// The Bot of `session` may narrow the servers.
    pub fn add_server_tools(&self, registry: &mut ToolRegistry, policy: &nola_engine::EffectivePolicy, session: &str, cancel: &AtomicBool) {
        let Some(app) = FROM_APP.get() else { return };
        // The same rules as at the moment of a call.
        let mut policy = policy.clone();
        policy.apply_durable_grants(&self.store, session, &self.workspace_root);
        policy.apply_stored_user_rules(&self.store);
        let may_run = |spec: &nola_types::ToolSpec| policy.evaluate(spec, &serde_json::json!({}), &self.workspace_root).action == nola_types::PermissionAction::Allow;
        // Nobody waits for servers whose tools could not run anyway.
        let any = tool_helpers::deferred_spec("mcp_any_tool", "", serde_json::Value::Null, nola_types::CapabilityDomain::Mcp, false);
        let named = policy.rules.iter().any(|rule| rule.action == nola_types::PermissionAction::Allow && rule.tool_pattern.starts_with("mcp_"));
        if !named && !may_run(&any) { return; }
        (app.server_tools)(self, registry, cancel, session);
        let refused: Vec<String> = registry.all_specs().into_iter()
            .filter(|spec| registry.get(&spec.schema.name).is_some_and(|tool| tool.mcp_identity().is_some()) && !may_run(spec))
            .map(|spec| spec.schema.name).collect();
        for name in refused { registry.unregister(&name); }
    }

    /// Register all business-module tools as `ToolTier::Deferred` on `ToolRegistry`
    /// so Turn-0 tool schemas stay compact (~12 core tools) while all modules remain callable!
    pub fn register_tools(self: &Arc<Self>, registry: &mut ToolRegistry) {
        skills::register_tools(self, registry);
        memory::register_tools(self, registry);
        code_memory::register_code_memory_tools(registry, Arc::new(self.store.clone()));
        goals_sops::register_tools(self, registry);
        rooms_peers::register_tools(self, registry);
        data_sources::register_tools(self, registry);
        automations_messaging::register_tools(self, registry);
        local_models_plugins::register_tools(self, registry);
        custom_tools::register_tools(self, registry);
        bots::register_tools(self, registry);
    }
}
