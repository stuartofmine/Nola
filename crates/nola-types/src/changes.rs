// SPDX-License-Identifier: AGPL-3.0-only
//! Topics of the Core change feed. This is the only place that decides which
//! client projections depend on which stored records.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeTopic {
    /// Conversation list, titles, folders, pins and drafts-independent metadata.
    Conversations,
    /// Settings of an open conversation: model, permission, goal, plan, sources.
    ConversationState,
    /// Runs, delegated tasks and pending approvals or questions.
    Activity,
    Models,
    Memory,
    DataSources,
    Automations,
    /// Bots, experts and rooms.
    Agents,
    /// Skills, plugins, MCP servers, custom tools and toolsets.
    Capabilities,
    Goals,
    Notifications,
    /// Paired workers, verification runs and connected devices.
    Devices,
    /// Messaging channels and their pairing state.
    Channels,
    /// Permission rules, security policy and durable grants.
    Permissions,
    /// Product and assistant preferences.
    Settings,
    Updates,
}

impl ChangeTopic {
    pub const ALL: [Self; 16] = [
        Self::Conversations, Self::ConversationState, Self::Activity, Self::Models, Self::Memory,
        Self::DataSources, Self::Automations, Self::Agents, Self::Capabilities, Self::Goals,
        Self::Notifications, Self::Devices, Self::Channels, Self::Permissions, Self::Settings, Self::Updates,
    ];

    /// Projections derived from one storage family. Private bookkeeping such as
    /// journals, receipts and checkpoints has its own cursor and maps to nothing.
    pub fn for_source(source: &str) -> &'static [Self] {
        use ChangeTopic::*;
        if let Some(kind) = source.strip_prefix("record:") {
            return match kind {
                // The privacy policy lists every connection and source with what it may read.
                "model_connection" => &[Models, Permissions],
                "model" | "model_account" | "local_model" => &[Models],
                "memory_meta" | "memory_strategy" => &[Memory],
                "data_source" => &[DataSources, Permissions],
                "data_source_usage" => &[DataSources],
                "automation" | "automation_run" | "automation_result" | "automation_stats" => &[Automations, Activity],
                "bot" | "expert_peer" | "expert_template" | "agent_room" | "room_participant_state" => &[Agents],
                "plugin" | "plugin_bundle" | "installed_plugin_tools" | "custom_tools" | "toolsets"
                | "skill" | "skill_skip" => &[Capabilities],
                "goal" => &[Goals, Activity],
                "sop" | "sop_run" => &[Goals],
                "notification_item" => &[Notifications],
                "runtime_task" | "durable_task" | "mobile_delegated_task" | "orchestration_run"
                | "orchestration_work_item" | "ui_surface" => &[Activity],
                "verify_node" | "verify_worker_token" => &[Devices],
                "verify_run" | "verify_job" | "verify_approval" | "verify_job_dialogue_v1" => &[Devices, Activity],
                // Files and restore points listed beside an open conversation.
                "conversation_resource" | "workspace_checkpoint" => &[ConversationState],
                "messaging_channel" => &[Channels],
                "permission_grant" => &[Permissions],
                _ => &[],
            };
        }
        let Some(key) = source.strip_prefix("kv:") else {
            return match source {
                "sessions" => &[Conversations],
                "memory_items" => &[Memory],
                "mcp_servers" => &[Capabilities],
                _ => &[],
            };
        };
        match key {
            "conv_metadata" | "conversation_tombstone" | "conversation_handoff" | "archive_directory_revision" => &[Conversations],
            // Model, thinking level, permission and pin edits appear both in the list and in the open conversation.
            "conv_meta" | "conv_settings" => &[Conversations, ConversationState],
            "conv_perm" | "active_perm_policy" | "conv_grants" => &[ConversationState, Permissions],
            "conv_goal" | "goal_for_conv" => &[ConversationState, Goals],
            "conv_knowledge" | "conv_data_sources" | "ds_override" | "aux_conv_sources" | "conversation_access"
            | "conv_resources" | "conv_room" | "plan" | "plan_mode" | "todos" | "tool_sources"
            | "session_queue" | "ui_queue" => &[ConversationState],
            "model_conn_selections" => &[Models, ConversationState],
            "current_run" | "live_turn" | "run_terminal" | "open_waits" | "pending_permissions" | "worktree_fanout" => &[Activity],
            "nola_v2_applied_config" => &[Models, Permissions],
            "external_agent_profiles_v1" | "external_provider_env_policies"
            | "web_model_profiles" | "siwc_account" | "siwc_connection" | "model_disabled_connections"
            | "model_disabled_models" | "model_gateway_access" | "model_catalog_refreshed" | "endpoint_cred_rev"
            | "local_model_download" | "local_model_downloads_v2" | "local_model_download_meta" | "model_runtime" => &[Models],
            "agent_directory_revision" | "room_revision" | "room_participants" => &[Agents],
            "skill_settings_revision" | "skill_disabled" | "mcp_deleted" | "mcp_oauth"
            | "plugin_sidebar_prefs" => &[Capabilities],
            "im_channel_config" | "im_pairing_codes" | "im_thread_binding" | "messaging_channel_worker" => &[Channels],
            "permission_rules" | "security_policy_v1" => &[Permissions],
            "agent_settings" => &[Settings, Permissions],
            "notification_preferences" => &[Notifications, Settings],
            "assistant_memory_default" => &[Settings, Memory],
            "product_setting" | "tui_locale" => &[Settings],
            "latest_update_snapshot" => &[Updates],
            "paired_worker" | "paired_latest" | "relay" => &[Devices],
            "chat.default_model" => &[Settings, Models],
            other if other.contains('.') => &[Settings],
            _ => &[],
        }
    }
}
