// SPDX-License-Identifier: Apache-2.0
// Conservative current-protocol observation subset of ApplicationCommand::is_read_only_query.
// Unknown commands retain mutation ordering. Names/prompt text never imply authority.
import Foundation

extension IOSApplicationRuntime {
    nonisolated static func isReadOnlyCommand(type: String, arguments: [String: Any]) -> Bool {
        switch type {
        case "agent_room":
            let kind = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["child_history", "peer_exchanges", "child_conversations", "role_templates", "directory", "read", "list", "for_conversation", "submission", "submissions", "execution_intent", "list_rooms", "list_experts", "list_role_templates", "list_templates", "get_room"].contains(kind ?? "")
        case "runtime_task":
            let kind = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["get", "list", "list_all", "read_owned_cancellation"].contains(kind ?? "")
        case "auxiliary_invocation":
            let kind = (arguments["command"] as? [String: Any])?["type"] as? String
            return kind == "inspect" || kind == "inspect_source"
        case "data_source":
            let kind = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["get", "list", "get_conversation_override", "resolve_for_conversation", "resolve_sources", "list_usage"].contains(kind ?? "")
        case "health", "sessions_list", "events_after", "projection_snapshot",
             "conversation_runtime_snapshot", "conversation_control_get", "security_policy_get", "execution_backends_list", "execution_backends_usage", "chatgpt_plan_status", "notifications_list", "notifications_preferences_get", "orchestration_list", "orchestration_diff",
             "custom_tools_list", "toolsets_list", "toolset_export",
             "projection_event_suffix", "projection_cursor_wait", "module_list", "memory_search",
             "list_activity", "load_activity_detail", "preview_ui_surface",
             "read_expert_exchange_capability", "read_ui_authority", "read_ui_capability", "read_ui_surface", "read_ui_surface_revision", "read_ui_surface_changes", "list_ui_surfaces", "command_receipt",
             "load_run_identity", "load_run_delivery_ownership", "load_run_cancellation_delivery_facts",
             "load_conversation", "list_conversations", "list_root_conversations", "load_conversation_settings", "load_conversation_metadata",
             "load_conversation_export_page", "read_conversation_export_range",
             "read_conversation_text_range", "search_conversation_text",
             "read_conversation_resource", "list_conversation_resources", "read_conversation_tool_sources", "read_conversation_tool_source_range", "read_conversation_part_derivation",
             "load_committed_host_requests", "load_runtime_effect_work_schedule", "load_host_execution_state",
             "load_session_projection", "load_session_goal_projection", "load_goal_control_observation", "load_goal_execution_owner", "validate_mobile_run_recovery_authority",
             "query_claimable_memory_jobs", "build_memory_worker_plan", "read_remote_submission_intent", "read_admitted_remote_run_identity", "read_remote_submission_request",
             "peek_agent_command", "load_task_guidance_receipt",
             "capture_mobile_delegation_configuration", "load_mobile_task_child_configuration", "load_mobile_task_wake_plan",
             "inspect_mobile_permission_request", "inspect_mobile_mcp_request",
             "load_task_child_conversation_window", "load_conversation_projection_v1", "load_conversation_projection_page_v1",
             "load_conversation_source_owner", "load_conversation_projection_window_v1", "load_conversation_projection_window_update_v1",
             "load_conversation_tail_snapshot_v1", "load_conversation_context_usage_v1",
             "load_conversation_permission_projection_v1", "load_conversation_task_projection_v1",
             "load_prepared_in_place_resend", "load_prepared_edited_resend", "load_today_facts", "list_recoverable_runs", "list_open_user_input_waits", "list_owned_task_user_input_waits", "load_user_input_wait",
             "inspect_run_recovery", "validate_run_recovery_authority", "encode_host_worker_identity", "inspect_cancellation_process_owners", "validate_cancellation_process_observations", "inspect_run_process_owners", "validate_run_process_observations", "get_conversation_access", "get_conversation_system_sources", "read_permission_configuration", "effective_permission_grants", "inspect_owned_task_recovery", "inspect_unknown_effect_recovery", "load_exact_run_invocation", "load_exact_run_trace_replay",
             "canonical_run_terminal", "active_run", "current_run", "local_assistant_run_terminal_seal",
             "local_assistant_journal_head", "local_run_assistant_journal_heads", "local_run_context_usage",
             "read_assistant_journal", "read_assistant_journal_range", "read_assistant_journal_parts",
             "read_assistant_journal_part_changes", "read_assistant_journal_manifest", "read_assistant_journal_chunk",
             "read_assistant_journal_record_chunk", "next_assistant_journal_content", "read_historical_part",
             "local_run_message_admission_head", "read_run_message_admissions",
             "read_local_assistant_run_terminal_manifest", "run_message_admission_reception_state",
             "assistant_journal_reception_state", "get_product_setting", "get_sync_cursor", "pending_sync_changes", "load_checkpoint",
             "trace_events_after", "trace_runs_for_conversation", "latest_trace_id",
             "resolve_model_reasoning", "resolve_remote_model_profile", "query_automation_occurrences", "resolve_chat_model", "admit_host_output",
             "step_compaction_summary", "evaluate_compaction_maintenance",
             "load_auxiliary_source_slot", "load_auxiliary_operation", "list_conversation_auxiliary_sources":
            return true
        case "context":
            let kind = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["count_checkpoints", "prepare_compaction", "prepare_maintenance", "load_checkpoint"].contains(kind ?? "")
        case "conversation_plan":
            let kind = (arguments["command"] as? [String: Any])?["type"] as? String
            return arguments["plan"] == nil && ["get", "history", "diff"].contains(kind ?? "")
        case "model":
            guard let command = arguments["command"] as? [String: Any], let kind = command["type"] as? String else { return false }
            return ["get_profile", "list_profiles", "get_runtime", "get_connection", "list_connections",
                    "get_account", "list_accounts", "list_gateway_attempts"].contains(kind)
        case "skill":
            guard let command = arguments["command"] as? [String: Any], let kind = command["type"] as? String else { return false }
            return ["list", "list_editors", "get", "get_editor", "load_catalog", "github_search"].contains(kind)
        case "mcp":
            guard let command = arguments["command"] as? [String: Any], let kind = command["type"] as? String else { return false }
            return ["list", "get"].contains(kind)
        case "memory":
            guard let command = arguments["command"] as? [String: Any], let kind = command["type"] as? String else { return false }
            return ["list", "get", "get_many", "usage_stats", "recall", "search"].contains(kind)
        default: return false
        }
    }
}
