// SPDX-License-Identifier: AGPL-3.0-only
//! Schema-driven Coordinator tools for orchestrating multiple external CLI agents
//! (`codex`, `claude_code`, `antigravity`, `opencode`) from inside Nola conversations.

use crate::json_args::JsonValueExt;
use std::sync::Arc;

use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{CapabilityDomain, ModelTier, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use serde_json::{json, Value};

use super::{
    parse_reasoning_effort_strict, ExternalAgentOrchestrator, MergePolicy, OrchestrationRun,
    WorkItem, WorkItemSpec, WorkRoleKind, WorkspaceMode, KIND_ORCHESTRATION_RUN,
    KIND_ORCHESTRATION_WORK_ITEM,
};

fn ensure_run_owned_by_session(store: &Store, ctx: &ToolContext, run_id: &str) -> Result<(), String> {
    let run: OrchestrationRun = store
        .get_module_record(KIND_ORCHESTRATION_RUN, run_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("orchestration run '{run_id}' not found"))?;
    if let Some(owner) = run.conversation_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        if owner != ctx.session_id.trim() {
            return Err(format!(
                "orchestration run '{run_id}' does not belong to the active conversation"
            ));
        }
    }
    Ok(())
}

fn ensure_work_owned_by_session(store: &Store, ctx: &ToolContext, work_id: &str) -> Result<(), String> {
    let item: WorkItem = store
        .get_module_record(KIND_ORCHESTRATION_WORK_ITEM, work_id)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("work item '{work_id}' not found"))?;
    ensure_run_owned_by_session(store, ctx, &item.run_id)
}

pub fn register_orchestration_tools(registry: &mut ToolRegistry, store: Store) {
    crate::continuity::register_history_tool(registry, store.clone());
    crate::verify_runtime::register_verification_tool(registry, store.clone());
    registry.register(Arc::new(DispatchExternalWorkTool { store: store.clone() }));
    registry.register(Arc::new(AwaitExternalWorkTool { store: store.clone() }));
    registry.register(Arc::new(SendExternalFollowupTool { store: store.clone() }));
    registry.register(Arc::new(InspectWorkDiffTool { store: store.clone() }));
    registry.register(Arc::new(MergeOrDiscardWorkTool { store }));
}

struct DispatchExternalWorkTool {
    store: Store,
}

impl ToolHandler for DispatchExternalWorkTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "dispatch_external_work".into(),
                description: "Dispatch one or more tasks across Nola built-in models, saved Experts (expert_id), or supported external CLI agents with DAG depends_on, owned_paths conflict protection, and automatic Git worktree isolation for write tasks. This returns an orch_ ID. For paired worker nodes or target_os constraints use verify_work instead.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Short goal title for this orchestration run." },
                        "merge_policy": { "type": "string", "enum": ["cautious", "allow_all"], "description": "cautious (default) leaves verified branches ready_to_merge for review; allow_all auto-merges clean verified branches." },
                        "isolation": { "type": "string", "enum": ["auto", "worktree", "cow", "layerfs"], "description": "Default workspace isolation backend for worktree items: auto, worktree, cow (APFS/Btrfs reflink), or layerfs." },
                        "max_concurrency": { "type": "integer", "minimum": 1, "maximum": 64, "description": "Optional max concurrent workers per backend for this run (default 16, max 64)." },
                        "items": {
                            "type": "array",
                            "description": "Ordered list of work items (can mix experts, subagents, Nola built-in models, and external CLI agents in one DAG).",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "title": { "type": "string" },
                                    "prompt": { "type": "string" },
                                    "role": { "type": "string", "enum": ["subagent", "expert"] },
                                    "expert_id": { "type": "string", "description": "Optional saved ExpertPeer ID; inherits its prompt, backend, isolation mode, and verify_cmd." },
                                    "backend": {
                                        "type": "string",
                                        "enum": std::iter::once("auto")
                                            .chain(std::iter::once("nola"))
                                            .chain(nola_types::SUPPORTED_EXTERNAL_AGENTS.iter().map(|s| s.canonical_id))
                                            .collect::<Vec<_>>()
                                    },
                                    "model": { "type": "string" },
                                    "model_tier": { "type": "string", "enum": ["inherit", "fast", "balanced", "strong"], "description": "Optional semantic model tier for Nola native workers (inherit, fast, balanced, strong)." },
                                    "reasoning_effort": { "type": "string", "enum": ["low", "medium", "high", "max"], "description": "Optional reasoning effort level for this work item." },
                                    "workspace_mode": { "type": "string", "enum": ["worktree", "inherit"] },
                                    "isolation": { "type": "string", "enum": ["auto", "worktree", "cow", "layerfs"], "description": "Optional per-item workspace isolation backend override." },
                                    "owned_paths": { "type": "array", "items": { "type": "string" } },
                                    "depends_on": { "type": "array", "items": { "type": "string" } },
                                    "verify_cmd": { "type": "string" }
                                },
                                "required": ["title", "prompt"]
                            }
                        }
                    },
                    "required": ["items"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let title = args.str_any(&["title"])
            .unwrap_or("External Agent Run")
            .to_string();
        let merge_policy = MergePolicy::parse(args.str_any(&["merge_policy"]));
        let default_isolation = args.str_any(&["isolation"]).map(ToString::to_string);
        let max_concurrency = args
            .u64_any(&["max_concurrency"])
            .map(|n| (n as usize).clamp(1, 64));
        let Some(raw_items) = args.arr_any(&["items"]) else {
            return ToolExecutionResult::err_structured(
                "invalid_arguments",
                "missing 'items' array",
                None,
            );
        };
        let mut specs = Vec::with_capacity(raw_items.len());
        for item in raw_items {
            let Some(prompt) = item.str_any(&["prompt"]) else {
                return ToolExecutionResult::err_structured(
                    "invalid_arguments",
                    "each work item requires 'prompt'",
                    None,
                );
            };
            let backend = item.str_any(&["backend"])
                .unwrap_or("auto");
            let model_tier = match item.str_non_empty(&["model_tier"]) {
                Some(raw) => match ModelTier::parse_strict(raw) {
                    Ok(tier) => Some(tier.as_str().to_string()),
                    Err(err) => {
                        return ToolExecutionResult::err_structured("invalid_arguments", &err, None);
                    }
                },
                None => None,
            };
            let reasoning_effort = match item.str_non_empty(&["reasoning_effort"]) {
                Some(raw) => match parse_reasoning_effort_strict(raw) {
                    Ok(eff) => Some(eff),
                    Err(err) => {
                        return ToolExecutionResult::err_structured("invalid_arguments", &err, None);
                    }
                },
                None => None,
            };
            specs.push(WorkItemSpec {
                id: item.str_any(&["id"]).map(ToString::to_string),
                title: item.str_any(&["title"])
                    .unwrap_or("Orchestrated task")
                    .to_string(),
                prompt: prompt.to_string(),
                backend: backend.to_string(),
                role_kind: WorkRoleKind::parse(item.str_any(&["role"])),
                expert_id: item.str_any(&["expert_id"])
                    .map(ToString::to_string),
                model: item.str_any(&["model"]).map(ToString::to_string),
                model_tier,
                reasoning_effort,
                workspace_mode: item.str_any(&["workspace_mode"])
                    .map(|m| WorkspaceMode::parse(Some(m))),
                isolation: item
                    .str_any(&["isolation"])
                    .map(ToString::to_string)
                    .or_else(|| default_isolation.clone()),
                owned_paths: item.arr_any(&["owned_paths"])
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                depends_on: item.arr_any(&["depends_on"])
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                verify_cmd: item.str_any(&["verify_cmd"])
                    .map(ToString::to_string),
            });
        }
        match ExternalAgentOrchestrator::global().create_and_start_run_with_options(
            &self.store,
            title,
            Some(ctx.session_id.clone()),
            ctx.workspace_root.clone(),
            merge_policy,
            specs,
            max_concurrency,
        ) {
            Ok((run, items)) => ToolExecutionResult::ok_structured(
                json!({ "run": run, "work_items": items }),
                "Dispatched external-agent orchestration run",
            ),
            Err(e) => ToolExecutionResult::err_structured("orchestration_dispatch_failed", &e, None),
        }
    }
}

struct AwaitExternalWorkTool {
    store: Store,
}

impl ToolHandler for AwaitExternalWorkTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "await_external_work".into(),
                description: "Wait for an external-agent orchestration run to finish (or inspect its latest work_items status and output summaries).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "run_id": { "type": "string" },
                        "timeout_secs": { "type": "integer", "minimum": 1, "maximum": 600 }
                    },
                    "required": ["run_id"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::FilesRead,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(run_id) = args.str_any(&["run_id"]) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing run_id", None);
        };
        if let Err(e) = ensure_run_owned_by_session(&self.store, ctx, run_id) {
            return ToolExecutionResult::err_structured("forbidden", &e, None);
        }
        let timeout_secs = args.u64_any(&["timeout_secs"])
            .unwrap_or(120);
        match ExternalAgentOrchestrator::global().await_run(
            &self.store,
            run_id,
            timeout_secs,
            ctx.cancel.as_deref(),
        ) {
            Ok(detail) => ToolExecutionResult::ok_structured(detail, "Retrieved orchestration run status"),
            Err(e) => ToolExecutionResult::err_structured("orchestration_await_failed", &e, None),
        }
    }
}

struct SendExternalFollowupTool {
    store: Store,
}

impl ToolHandler for SendExternalFollowupTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "send_external_followup".into(),
                description: "Resume an existing external-agent work item in its original worktree using its saved external_session_id to fix issues or address review feedback.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "work_id": { "type": "string" },
                        "prompt": { "type": "string" }
                    },
                    "required": ["work_id", "prompt"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(work_id) = args.str_any(&["work_id"]) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing work_id", None);
        };
        if let Err(e) = ensure_work_owned_by_session(&self.store, ctx, work_id) {
            return ToolExecutionResult::err_structured("forbidden", &e, None);
        }
        let Some(prompt) = args.str_any(&["prompt"]) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing prompt", None);
        };
        match ExternalAgentOrchestrator::global().send_followup(&self.store, work_id, prompt) {
            Ok(item) => ToolExecutionResult::ok_structured(
                json!({ "work_item": item }),
                "Completed external-agent followup",
            ),
            Err(e) => ToolExecutionResult::err_structured("orchestration_followup_failed", &e, None),
        }
    }
}

struct InspectWorkDiffTool {
    store: Store,
}

impl ToolHandler for InspectWorkDiffTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "inspect_work_diff".into(),
                description: "Inspect git status, diff stat, patch, and verification output of an isolated external-agent worktree.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "work_id": { "type": "string" }
                    },
                    "required": ["work_id"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::FilesRead,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(work_id) = args.str_any(&["work_id"]) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing work_id", None);
        };
        if let Err(e) = ensure_work_owned_by_session(&self.store, ctx, work_id) {
            return ToolExecutionResult::err_structured("forbidden", &e, None);
        }
        match ExternalAgentOrchestrator::global().inspect_work_diff(&self.store, work_id) {
            Ok(report) => ToolExecutionResult::ok_structured(
                serde_json::to_value(&report).unwrap_or(Value::Null),
                "Inspected external-agent worktree diff",
            ),
            Err(e) => ToolExecutionResult::err_structured("orchestration_diff_failed", &e, None),
        }
    }
}

struct MergeOrDiscardWorkTool {
    store: Store,
}

impl ToolHandler for MergeOrDiscardWorkTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "merge_or_discard_work".into(),
                description: "Merge a verified external-agent worktree branch into the main workspace (and clean up the worktree), or discard the branch and remove the worktree.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "work_id": { "type": "string" },
                        "action": { "type": "string", "enum": ["merge", "discard"] }
                    },
                    "required": ["work_id", "action"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::FilesWrite,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(work_id) = args.str_any(&["work_id"]) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing work_id", None);
        };
        if let Err(e) = ensure_work_owned_by_session(&self.store, ctx, work_id) {
            return ToolExecutionResult::err_structured("forbidden", &e, None);
        }
        let action = args.str_any(&["action"]).unwrap_or("merge");
        let res = match action {
            "discard" => ExternalAgentOrchestrator::global().discard_work_branch(&self.store, work_id),
            _ => ExternalAgentOrchestrator::global().merge_work_branch(&self.store, work_id),
        };
        match res {
            Ok(item) => ToolExecutionResult::ok_structured(
                json!({ "work_item": item }),
                "Updated external-agent worktree branch",
            ),
            Err(e) => ToolExecutionResult::err_structured("orchestration_merge_failed", &e, None),
        }
    }
}
