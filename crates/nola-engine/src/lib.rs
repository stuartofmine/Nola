// SPDX-License-Identifier: AGPL-3.0-only
//! Lean Nola v2 Core Agent Harness:
//! - Immutable frozen system prefix + prefix-stable deferred tool activation
//! - 6-stage `ToolExecutionMiddleware` (Normalize -> Policy -> PreHooks -> Exec -> PostHooks -> Receipt)
//! - Workspace-trusted `.nola/settings*.json` & `.nola/hooks.json` with `--resume` persistence
//! - Two-tier compaction (Tier-1 zero-cost micro-compaction committing partial savings -> Tier-2 summary)
//! - Parallel read-only tool batches + clean loop guard + cancellation safety.

mod attachment_history;
pub mod atif;
pub mod bot_context;
pub mod catalog;
pub mod cluster_bus;
pub mod compaction;
pub mod conversation_title;
pub mod expert_executor;
pub mod hooks;
pub mod loop_guard;
pub mod loop_runner;
pub mod middleware;
pub mod planning;
pub mod policy;
pub mod project_instructions;
mod resume;
pub mod runtime;
pub mod subagents;
pub mod tool_policy;
pub mod toolsets;
pub mod verify_gate;

pub use atif::AtifRecorder;

/// Where the large tool outputs of this database's chats are kept. In memory there is no such place.
pub fn tool_outputs(store: &nola_store::Store) -> Option<nola_tools::OutputStore> {
    store.database_path().ok().flatten().map(|path| nola_tools::OutputStore::of_database(&path))
}

pub use catalog::{ForceToolSet, ToolCatalog};
pub use cluster_bus::{
    register_cluster_tools, AgentMessage, AgentMessageTool, BlackboardEntry, ClusterBlackboard,
    ClusterBlackboardTool, ClusterBus, PathClaimConflict, PathClaimResult, BROADCAST_TARGET,
    KIND_CLUSTER_BLACKBOARD, KIND_CLUSTER_MESSAGE,
};
pub use compaction::{
    compact_history_force, CompactionLoopBreaker, CompactionReport,
    CompactionSummaryMetadata,
};
pub use expert_executor::{
    list_execution_targets, register_execution_targets_provider, register_tier_route_resolver,
    resolve_execution_target, ExecutionTargetsProviderFn, ResolvedExecutionTarget,
    TierRouteResolverFn,
};
pub use hooks::HookRunner;
pub use loop_guard::{
    investigation_identity, semantic_observation_arguments, InvestigationIdentity, LoopGuard,
    LoopGuardVerdict,
};
pub use loop_runner::{
    FallbackResolver,
    compact_session_now, load_session_usage, validate_json_output, workspace_memory_namespace,
    AgentEngine, AgentError, AgentEvent, AgentRunConfig, AgentRunResult, HttpModelCaller,
    ModelCaller, ModifiedFileRecord, SourceDeliveryCheck,
    VerificationCheckRecord, VerificationSummary,
};
pub use middleware::{ApprovalCallback, MiddlewareOutcome, ToolExecutionMiddleware};
pub use planning::{
    approve_agent_plan, is_plan_mode, load_session_plan, load_session_todos,
    register_planning_tools, set_plan_mode, PlanningState, TodoItem, UserInputCallback,
};
pub use policy::{
    approval_target_key_for_workspace, classify_approval_metadata,
    approval_review_text, classify_approval_metadata_for_profile, dispatched_work_text, spoken_arguments, is_external_send, is_protected_workspace_meta_path,
    is_readonly_safe_shell_command, approval_review_args, is_sandbox_escalation_approval, is_sensitive_path,
    load_active_permission_grants, persist_permission_grant, sandbox_escalate_command_pattern, describe_resource_pattern, RuleCoverage,
    suggest_command_prefix, ApprovalMetadata, DurablePermissionGrant, EffectivePolicy,
};
pub use runtime::{
    ApprovalResolution, BackgroundTaskSummary, CompletedTurnArtifact, ConversationControlState,
    ConversationPhase, ConversationRuntime, ConversationSnapshot, InteractionHub, LivePosition, LiveTurnSnapshot,
    QueuedMessageItem,
    StageSummary, TurnActivityStage,
    PendingInteractionView, PersonNeeded, ToolCallRecord, ToolCallStatus, RUNTIME_SNAPSHOT_SCHEMA_VERSION,
};
pub use subagents::{
    register_subagent_tools, ListExecutionTargetsTool, ParentSessionConfig, SubagentManager,
    SubagentObserver, SubagentSpawnOptions, SubagentTaskSnapshot, SubagentToolFactory, TaskStatus,
    WaitMode,
};
pub use verify_gate::{
    audit_git_patch, clean_subprocess_env, is_hard_protected_rel_path, is_subpath_ci,
    normalize_rel_path, paths_overlap_ci, preflight_cross_platform_paths,
    ClusterGateSnapshot, SpawnGatekeeper, SubtaskDispatchSpec, VerifyAccessMode,
    VerifyTaskMode, HARD_PROTECTED_PREFIXES,
};
