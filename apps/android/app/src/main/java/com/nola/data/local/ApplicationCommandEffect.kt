package com.nola.data.local

import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

/** Conservative observation subset from ApplicationCommand::is_read_only_query.
 * Unknown commands retain the durable write path. This does not grant authority.
 */
internal object ApplicationCommandEffect {
    private val observations = setOf(
        "health", "sessions_list", "events_after", "projection_snapshot",
        "conversation_runtime_snapshot", "conversation_control_get", "security_policy_get", "execution_backends_list", "execution_backends_usage", "chatgpt_plan_status", "notifications_list", "notifications_preferences_get", "orchestration_list", "orchestration_diff",
        "custom_tools_list", "toolsets_list", "toolset_export",
        "projection_event_suffix", "projection_cursor_wait", "module_list", "memory_search",
        "list_activity", "load_activity_detail", "read_expert_exchange_capability",
        "preview_ui_surface", "read_ui_authority", "get_conversation_access", "get_conversation_system_sources", "read_ui_capability", "read_ui_surface", "read_ui_surface_revision", "read_ui_surface_changes", "list_ui_surfaces", "peek_agent_command",
        "inspect_owned_task_recovery", "inspect_unknown_effect_recovery", "inspect_run_recovery", "read_permission_configuration", "effective_permission_grants", "load_exact_run_invocation", "load_exact_run_trace_replay", "validate_run_recovery_authority", "validate_mobile_run_recovery_authority", "encode_host_worker_identity",
        "inspect_cancellation_process_owners", "validate_cancellation_process_observations",
        "inspect_run_process_owners", "validate_run_process_observations",
        "load_committed_host_requests", "load_host_execution_state", "active_run", "current_run", "list_recoverable_runs",
        "load_run_identity", "load_run_delivery_ownership", "load_run_cancellation_delivery_facts", "load_runtime_effect_work_schedule",
        "local_assistant_run_terminal_seal", "load_conversation_task_projection_v1", "read_historical_part",
        "canonical_run_terminal", "read_assistant_journal", "local_assistant_journal_head", "local_run_assistant_journal_heads",
        "local_run_message_admission_head", "local_run_context_usage", "read_run_message_admissions", "run_message_admission_reception_state",
        "read_local_assistant_run_terminal_manifest", "read_assistant_journal_range", "read_assistant_journal_parts",
        "read_assistant_journal_part_changes", "read_assistant_journal_manifest", "read_assistant_journal_chunk",
        "read_assistant_journal_record_chunk", "next_assistant_journal_content", "assistant_journal_reception_state",
        "trace_events_after", "trace_runs_for_conversation", "latest_trace_id", "resolve_model_reasoning", "resolve_remote_model_profile", "query_automation_occurrences", "resolve_chat_model", "admit_host_output",
        "command_receipt", "get_product_setting", "pending_sync_changes", "get_sync_cursor", "load_checkpoint",
        "load_prepared_in_place_resend", "load_prepared_edited_resend", "load_today_facts", "load_conversation", "list_conversations", "list_root_conversations", "load_conversation_export_page", "read_conversation_export_range", "load_conversation_settings", "load_conversation_metadata", "load_session_projection", "load_session_goal_projection", "load_goal_control_observation", "load_goal_execution_owner",
        "read_conversation_text_range", "search_conversation_text",
        "read_conversation_resource", "list_conversation_resources", "read_conversation_tool_sources", "read_conversation_tool_source_range", "read_conversation_part_derivation",
        "load_task_child_conversation_window", "load_conversation_projection_v1", "load_conversation_projection_page_v1",
        "capture_mobile_delegation_configuration", "load_mobile_task_child_configuration",
        "load_mobile_task_wake_plan", "inspect_mobile_permission_request", "inspect_mobile_mcp_request", "load_conversation_source_owner", "load_conversation_projection_window_v1", "load_conversation_projection_window_update_v1",
        "load_conversation_tail_snapshot_v1", "load_conversation_context_usage_v1",
        "read_remote_submission_intent", "read_admitted_remote_run_identity", "read_remote_submission_request", "list_open_user_input_waits", "list_owned_task_user_input_waits",
        "load_user_input_wait", "load_conversation_permission_projection_v1",
        "query_claimable_memory_jobs", "build_memory_worker_plan", "load_task_guidance_receipt",
        "step_compaction_summary", "evaluate_compaction_maintenance",
        "load_auxiliary_source_slot", "load_auxiliary_operation", "list_conversation_auxiliary_sources",
        "observe_automation_execution", "observe_automation_worker"
    )
    private val nestedObservations = mapOf(
        "conversation_plan" to setOf("get", "history", "diff"),
        "runtime_task" to setOf("get", "list", "list_all", "read_owned_cancellation"),
        "auxiliary_invocation" to setOf("inspect", "inspect_source"),
        "agent_room" to setOf("peer_exchanges", "child_history", "child_conversations", "for_conversation", "role_templates", "directory", "read", "list", "submission", "submissions", "execution_intent", "list_rooms", "list_experts", "list_role_templates", "list_templates", "get_room"),
        "model" to setOf("get_profile", "list_profiles", "get_runtime", "list_connections", "get_connection", "list_accounts", "get_account", "list_gateway_attempts"),
        "skill" to setOf("list", "list_editors", "get", "get_editor", "load_catalog", "github_search"),
        "mcp" to setOf("list", "get"),
        "memory" to setOf("list", "get", "get_many", "usage_stats", "recall", "search"),
        "data_source" to setOf("get", "list", "resolve_for_conversation", "resolve_sources", "get_conversation_override", "list_usage"),
        "context" to setOf("count_checkpoints", "load_checkpoint", "prepare_compaction", "prepare_maintenance")
    )
    private val deepNestedObservations = mapOf(
        "automation" to mapOf(
            "definition" to setOf("list", "get"),
            "run" to setOf("list", "get", "load"),
        ),
    )

    fun isObservation(command: JsonObject): Boolean {
        val type = (command["type"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return false
        if (type in observations) return true
        if (type == "conversation_plan" && command.containsKey("plan")) return false
        val nested = command["command"] as? JsonObject ?: return false
        val nestedType = (nested["type"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return false
        if (nestedType in nestedObservations[type].orEmpty()) return true
        val deepNested = nested["command"] as? JsonObject ?: return false
        val deepNestedType = (deepNested["type"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return false
        return deepNestedType in deepNestedObservations[type]?.get(nestedType).orEmpty()
    }
}
