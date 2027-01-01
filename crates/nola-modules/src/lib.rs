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
pub mod automations_messaging;
pub mod bots;
pub mod code_memory;
pub mod command_lists;
pub mod custom_tools;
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
pub use rooms_peers::{
    attach_conversation, built_in_role_templates, deactivate_participant,
    join_room, list_active_room_experts, parse_expert_mentions,
    rejoin_room, RoomRuntime,
};
pub use scheduler::{
    automation_stats_summary,
    SchedulerRouteResolver, AutomationScheduler,
};
pub use skills::{
    extract_manifest_supporting_files, install_github_skill, prepare_github_skill_package,
    resolve_github_skill_install_spec, search_github_skills, validate_skill_relative_file_path,
    SkillSkipTool,
};
pub use updater::{
    check_for_update, current_update_target, download_update_package,
    UpdateCheckResult, UpdateManifest,
};

use std::path::PathBuf;
use std::sync::Arc;

use nola_store::{Store, StoreError};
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
