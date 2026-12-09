// SPDX-License-Identifier: Apache-2.0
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
pub mod code_memory;
pub mod data_sources;
pub mod source_access;
pub mod goal_worker;
pub mod goals_sops;
pub mod local_models_plugins;
pub mod memory;
pub mod notifications;
pub mod rooms_peers;
pub mod scheduler;
pub mod skills;
pub(crate) mod tool_helpers;
pub mod updater;

pub use automations_messaging::{
    build_outbound_webhook_payload, handle_inbound_webhook_turn, hmac_sha256,
    parse_inbound_webhook_payload, send_channel_message, sign_dingtalk_webhook_url,
    spawn_messaging_channel_worker, verify_inbound_webhook_token,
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
    effective_mcp_servers, install_plugin_package, list_desktop_plugin_pages,
    list_harness_plugins, managed_engine_runtime_dir, probe_engine_status, probe_hardware,
    recommend_local_models, recommend_local_models_for_source, recommend_vllm_models_for_source,
    reconcile_enabled_plugins, remove_managed_engine_runtime, run_engine_setup,
    run_engine_setup_with_opt_in, run_engine_setup_with_opt_in_and_variant, search_hub_models,
    LlamaRuntimeVariant, LocalModelProcessManager, ModelDownloadManager, ModelDownloadPlan,
    ModelDownloadState, PluginRuntimeSummary,
};
pub use memory::{
    load_memory_metadata, save_memory_v2, search_memory_v2, ConversationRecallTool, MemoryKind,
    MemoryMetadata, MemoryOwner, MemoryProvenance, MemoryRecordV2, MemoryScope,
    MemorySearchFilter, MemorySensitivity, MemoryWorker,
};
pub use notifications::{
    clear_notifications, delete_notification, dispatch_notification, dispatch_notification_at,
    is_blocked_passive_source, list_notifications, load_client_focus,
    load_notification_preferences, mark_notifications_read, normalize_locale,
    patch_notification_preferences, render_notification, report_client_focus,
    save_notification_preferences, ClientFocusState, NotificationCandidate,
    NotificationDispatchDecision, NotificationKind, NotificationPreferences, NotificationRecord,
    NotificationTier, QuietHoursConfig, RenderedNotification, TierPreferences,
};
pub use rooms_peers::{
    attach_conversation, built_in_role_templates, deactivate_participant,
    delegate_remote_expert_peer, join_room, list_active_room_experts, parse_expert_mentions,
    rejoin_room, RoomRuntime,
};
pub use scheduler::{
    automation_stats_summary, cron_matches, spawn_background_scheduler, spawn_background_scheduler_dynamic, scheduler_tick,
    SchedulerRouteResolver, AutomationScheduler,
};
pub use skills::{
    extract_manifest_supporting_files, install_github_skill, prepare_github_skill_package,
    resolve_github_skill_install_spec, search_github_skills, validate_skill_relative_file_path,
    SkillSkipTool,
};
pub use updater::{
    check_for_update, current_update_target, download_update_package, is_newer_version,
    verify_artifact_sha256, UpdateCheckResult, UpdateManifest,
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
}

impl ModulesSuite {
    pub fn new(store: Store, workspace_root: PathBuf, user_home: Option<PathBuf>) -> Self {
        Self {
            store,
            workspace_root,
            user_home,
        }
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
            return self.store.with_write_tx(|tx| {
                tx.delete_module_record(local_models_plugins::KIND_PLUGIN_TOOLS, id)?;
                tx.delete_module_record(kind, id)
            });
        }
        self.store.delete_module_record(kind, id)
    }

    /// Register all business-module tools as `ToolTier::Deferred` on `ToolRegistry`
    /// so Turn-0 tool schemas stay compact (~12 core tools) while all modules remain callable!
    pub fn register_tools(self: &Arc<Self>, registry: &mut ToolRegistry) {
        a2ui::register_tools(self, registry);
        skills::register_tools(self, registry);
        memory::register_tools(self, registry);
        code_memory::register_code_memory_tools(registry, Arc::new(self.store.clone()));
        goals_sops::register_tools(self, registry);
        rooms_peers::register_tools(self, registry);
        data_sources::register_tools(self, registry);
        automations_messaging::register_tools(self, registry);
        local_models_plugins::register_tools(self, registry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nola_tools::ToolContext;
    use serde_json::json;

    #[test]
    fn all_business_modules_register_and_operate_end_to_end() {
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join(".nola/skills/demo");
        std::fs::create_dir_all(&skill_dir).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: demo\ndescription: Demo workflow\n---\nAlways run tests first.\n",
        )
        .unwrap();

        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(store, dir.path().to_path_buf(), None));
        let mut reg = ToolRegistry::with_builtin_tools();
        suite.register_tools(&mut reg);
        for expected_tool in [
            "conversation_recall",
            "document_search",
            "goal_complete",
            "sop_run_update",
            "skill_skip",
            "codebase_index",
            "codebase_search",
        ] {
            assert!(
                reg.get(expected_tool).is_some(),
                "expected tool '{expected_tool}' to be registered"
            );
        }
        let ctx = ToolContext::new(dir.path());

        // 1. Skills
        let sk = reg.execute("skill_load", &ctx, json!({"name": "demo"}));
        assert!(!sk.is_error);
        assert!(sk.payload.to_model_value()["body"]
            .as_str()
            .unwrap()
            .contains("Always run tests first"));

        // 2. Memory (FTS5)
        let ms = reg.execute(
            "memory_save",
            &ctx,
            json!({"title": "Deploy", "content": "Use blue-green rollout", "tags": ["ops"]}),
        );
        assert!(!ms.is_error);
        let mq = reg.execute("memory_search", &ctx, json!({"query": "blue-green"}));
        assert_eq!(mq.payload.to_model_value()["count"], 1);

        // 3. Goals & SOPs
        let g = reg.execute(
            "goal_manage",
            &ctx,
            json!({"action": "create", "title": "Release v2", "objective": "Pass all gates"}),
        );
        assert!(!g.is_error);
        let sop = reg.execute(
            "sop_manage",
            &ctx,
            json!({"action": "create", "name": "PR Review", "steps": ["check diff", "run tests"]}),
        );
        assert!(!sop.is_error);

        // 4. ExpertPeer & AgentRoom
        let peer = reg.execute(
            "room_manage",
            &ctx,
            json!({"action": "create_expert", "name": "Rust Auditor", "role": "Security", "system_prompt": "Audit rust"}),
        );
        assert!(!peer.is_error);
        let id = peer.payload.to_model_value()["id"].as_str().unwrap().to_string();
        let configured = suite.save_expert(&id, &json!({
            "availability": "disabled", "color": "violet",
            "defaults": {"allowedTools": ["read_file"], "expertReasoningEffort": "high", "modelSelectionID": "first"}
        }), "specialist").unwrap();
        let updated = reg.execute("room_manage", &ctx, json!({"action":"create_expert","id":id,"name":"Renamed"}));
        assert!(!updated.is_error);
        assert!(updated.payload.to_model_value().get("defaults").is_none());
        let saved = suite.get_record::<serde_json::Value>("expert_peer", &id).unwrap().unwrap();
        assert_eq!(saved["availability"], "disabled");
        assert_eq!(saved["color"], "violet");
        assert_eq!(saved["allowed_tools"], json!(["read_file"]));
        assert_eq!(saved["defaults"], configured["defaults"]);
        assert_eq!(saved["revision"], configured["revision"].as_i64().unwrap() + 1);
        for key in ["expected_agent_revision", "expected_directory_revision"] {
            let stale = suite.save_expert(&id, &json!({key:0,"availability":"active"}), "specialist");
            assert_eq!(stale.unwrap_err().0, "revision_conflict");
            assert_eq!(suite.get_record::<serde_json::Value>("expert_peer", &id).unwrap().unwrap(), saved);
        }
        let changed = suite.save_expert(&id, &json!({
            "defaults":{"modelSelectionID":"second","allowedTools":["grep"]}
        }), "specialist").unwrap();
        assert_eq!(changed["model_override"], "second");
        assert_eq!(changed["allowed_tools"], json!(["grep"]));
        let cleared = suite.save_expert(&id, &json!({"model_override":null,"allowed_tools":[]}), "specialist").unwrap();
        assert!(cleared["model_override"].is_null() && cleared["defaults"].get("modelSelectionID").is_none());
        assert_eq!(cleared["defaults"]["allowedTools"], json!([]));
        suite.save_expert(&id, &json!({
            "description":"Keep this display text",
            "defaults":{"systemPrompt":"Temporary prompt","allowedTools":["read_file"]}
        }), "specialist").unwrap();
        let native_clear = suite.save_expert(&id, &json!({"defaults":{}}), "specialist").unwrap();
        assert_eq!(native_clear["system_prompt"], "");
        assert_eq!(native_clear["allowed_tools"], json!([]));
        assert_eq!(native_clear["defaults"], json!({}));
        assert_eq!(native_clear["description"], "Keep this display text");
        let room = reg.execute(
            "room_manage",
            &ctx,
            json!({"action": "create_room", "name": "Architecture"}),
        );
        assert!(!room.is_error);

        // 5. DataSources
        let ds = reg.execute(
            "data_source_manage",
            &ctx,
            json!({"action": "create", "name": "Local Docs", "kind": "dir", "location": "."}),
        );
        assert!(!ds.is_error);

        // 6. Automations & Messaging
        let auto = reg.execute(
            "automation_manage",
            &ctx,
            json!({"action": "create", "name": "Nightly", "schedule": "0 2 * * *", "prompt": "Check CI"}),
        );
        assert!(!auto.is_error);
        let ch = reg.execute(
            "messaging_manage",
            &ctx,
            json!({"action": "create", "name": "Ops Hook", "kind": "webhook", "endpoint": "https://example.invalid/hook"}),
        );
        assert!(!ch.is_error);

        // 7. LocalModels & Plugins
        let lm = reg.execute(
            "local_model_manage",
            &ctx,
            json!({"action": "register", "name": "qwen3-8b", "engine": "strata"}),
        );
        assert!(!lm.is_error);
        let pl = reg.execute(
            "plugin_manage",
            &ctx,
            json!({"action": "register", "name": "git-helper", "version": "1.0.0", "entry_path": "./plugin.js"}),
        );
        assert!(!pl.is_error);

        // 8. Cron matcher, expert mention parser, MemoryWorker distillation, updater semver/sha256
        let dt = chrono::DateTime::parse_from_rfc3339("2026-11-25T04:15:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert!(cron_matches("*/15 4 * * *", dt));
        assert!(!cron_matches("0 5 * * *", dt));
        // Sunday = 7 alias & range-step check (2026-11-29 is Sunday)
        let sunday = chrono::DateTime::parse_from_rfc3339("2026-11-29T04:15:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert!(cron_matches("15 4 * * 7", sunday));
        assert!(cron_matches("15 4 * * 5-7", sunday));
        assert!(cron_matches("1-20/2 4 * * *", sunday));
        assert_eq!(
            parse_expert_mentions("Please ask @Rust_Auditor and @SecOps to check this"),
            vec!["Rust_Auditor", "SecOps"]
        );
        let fake_key = ["sk", "proj", "supersecretvalue1234567890"].join("-");
        let distilled = MemoryWorker::distill_turn(
            &suite,
            "proj",
            &format!("How should we deploy with key {fake_key}?"),
            &format!("Always run cargo test --offline --workspace and verify all 5 architectural gates before tagging (never leak {fake_key})."),
        )
        .unwrap()
        .unwrap();
        assert!(!distilled.content.contains(&fake_key));
        assert!(!distilled.title.contains(&fake_key));
        assert!(is_newer_version("2.0.0", "2.1.0"));
        assert!(is_newer_version("2.0.0-alpha.1", "2.1.0+build.4"));
        assert!(!is_newer_version("2.1.0", "2.0.9"));
        assert!(verify_artifact_sha256(
            b"nola",
            &nola_types::sha256_hex(b"nola")
        ));
    }
}
