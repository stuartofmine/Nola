// SPDX-License-Identifier: Apache-2.0
//! Schema-driven Coordinator tools for orchestrating multiple external CLI agents
//! (`codex`, `claude_code`, `antigravity`, `opencode`) from inside Nola conversations.

use std::sync::Arc;

use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use serde_json::{json, Value};

use super::{ExternalAgentOrchestrator, MergePolicy, WorkItemSpec, WorkRoleKind, WorkspaceMode};

pub fn register_orchestration_tools(registry: &mut ToolRegistry, store: Store) {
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
                description: "Dispatch one or more tasks across Nola built-in models, saved Experts (expert_id), or external CLI agents (codex, claude_code, antigravity, opencode) with DAG depends_on, owned_paths conflict protection, and automatic Git worktree isolation for write tasks.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string", "description": "Short goal title for this orchestration run." },
                        "merge_policy": { "type": "string", "enum": ["cautious", "allow_all"], "description": "cautious (default) leaves verified branches ready_to_merge for review; allow_all auto-merges clean verified branches." },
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
                                    "backend": { "type": "string", "enum": ["auto", "nola", "codex", "claude_code", "antigravity", "opencode"] },
                                    "model": { "type": "string" },
                                    "workspace_mode": { "type": "string", "enum": ["worktree", "inherit"] },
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
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("External Agent Run")
            .to_string();
        let merge_policy = MergePolicy::parse(args.get("merge_policy").and_then(Value::as_str));
        let Some(raw_items) = args.get("items").and_then(Value::as_array) else {
            return ToolExecutionResult::err_structured(
                "invalid_arguments",
                "missing 'items' array",
                None,
            );
        };
        let mut specs = Vec::with_capacity(raw_items.len());
        for item in raw_items {
            let Some(prompt) = item.get("prompt").and_then(Value::as_str) else {
                return ToolExecutionResult::err_structured(
                    "invalid_arguments",
                    "each work item requires 'prompt'",
                    None,
                );
            };
            let backend = item
                .get("backend")
                .and_then(Value::as_str)
                .unwrap_or("auto");
            specs.push(WorkItemSpec {
                id: item.get("id").and_then(Value::as_str).map(ToString::to_string),
                title: item
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("Orchestrated task")
                    .to_string(),
                prompt: prompt.to_string(),
                backend: backend.to_string(),
                role_kind: WorkRoleKind::parse(item.get("role").and_then(Value::as_str)),
                expert_id: item
                    .get("expert_id")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                model: item.get("model").and_then(Value::as_str).map(ToString::to_string),
                workspace_mode: item
                    .get("workspace_mode")
                    .and_then(Value::as_str)
                    .map(|m| WorkspaceMode::parse(Some(m))),
                owned_paths: item
                    .get("owned_paths")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                depends_on: item
                    .get("depends_on")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                verify_cmd: item
                    .get("verify_cmd")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
            });
        }
        match ExternalAgentOrchestrator::global().create_and_start_run(
            &self.store,
            title,
            Some(ctx.session_id.clone()),
            ctx.workspace_root.clone(),
            merge_policy,
            specs,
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

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(run_id) = args.get("run_id").and_then(Value::as_str) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing run_id", None);
        };
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(Value::as_u64)
            .unwrap_or(120);
        match ExternalAgentOrchestrator::global().await_run(&self.store, run_id, timeout_secs) {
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

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(work_id) = args.get("work_id").and_then(Value::as_str) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing work_id", None);
        };
        let Some(prompt) = args.get("prompt").and_then(Value::as_str) else {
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

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(work_id) = args.get("work_id").and_then(Value::as_str) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing work_id", None);
        };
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

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(work_id) = args.get("work_id").and_then(Value::as_str) else {
            return ToolExecutionResult::err_structured("invalid_arguments", "missing work_id", None);
        };
        let action = args.get("action").and_then(Value::as_str).unwrap_or("merge");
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
