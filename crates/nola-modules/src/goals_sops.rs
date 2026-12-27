// SPDX-License-Identifier: AGPL-3.0-only
//! Autonomous Goals and Standard Operating Procedures (SOPs) module.
//! Includes extended `GoalRecord` durability fields (`lease_until_ms`, `retry_count`,
//! `next_retry_at_ms`, `needs_user_question`, `acceptance_criteria`, `accepted`),
//! `goal_complete` acceptance verification, and `sop_run_update` step progress persistence.

use std::sync::Arc;

use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{new_id, now_ms, CapabilityDomain, GoalStatus, SopRecord, ToolExecutionResult, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::tool_helpers::{
    deferred_spec, delete_record_res, err_tool, list_records_res, ok_json, ok_val,
    unsupported_action, upsert_record_res, Args,
};
use crate::ModulesSuite;

pub const KIND_GOAL: &str = "goal";
pub const KIND_SOP: &str = "sop";
pub const KIND_SOP_RUN: &str = "sop_run";

/// Extended durable Goal record compatible with `nola_types::GoalRecord` JSON serialization
/// (all newly added durability/acceptance fields carry `#[serde(default)]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GoalRecord {
    pub id: String,
    pub title: String,
    pub objective: String,
    pub workspace_root: String,
    pub status: GoalStatus,
    #[serde(default)]
    pub progress_notes: Vec<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_until_ms: Option<i64>,
    #[serde(default)]
    pub retry_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_retry_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs_user_question: Option<String>,
    #[serde(default)]
    pub acceptance_criteria: Vec<String>,
    #[serde(default)]
    pub accepted: bool,
}

impl GoalRecord {
    pub fn worker_session_id(&self) -> String {
        format!("goal_{}", self.id)
    }

    pub fn is_needs_user(&self) -> bool {
        self.status == GoalStatus::Paused && self.needs_user_question.is_some()
    }

    pub fn into_base(self) -> nola_types::GoalRecord {
        nola_types::GoalRecord {
            id: self.id,
            title: self.title,
            objective: self.objective,
            workspace_root: self.workspace_root,
            status: self.status,
            progress_notes: self.progress_notes,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        }
    }
}

impl From<nola_types::GoalRecord> for GoalRecord {
    fn from(base: nola_types::GoalRecord) -> Self {
        Self {
            id: base.id,
            title: base.title,
            objective: base.objective,
            workspace_root: base.workspace_root,
            status: base.status,
            progress_notes: base.progress_notes,
            created_at_ms: base.created_at_ms,
            updated_at_ms: base.updated_at_ms,
            lease_until_ms: None,
            retry_count: 0,
            next_retry_at_ms: None,
            needs_user_question: None,
            acceptance_criteria: Vec::new(),
            accepted: false,
        }
    }
}

impl From<GoalRecord> for nola_types::GoalRecord {
    fn from(ext: GoalRecord) -> Self {
        ext.into_base()
    }
}

/// Step progress entry within a persisted `SopRunRecord`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SopStepProgress {
    pub index: usize,
    pub title: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub updated_at_ms: i64,
}

/// Durable execution state for an SOP run stored in `module_records("sop_run")`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SopRunRecord {
    pub id: String,
    pub sop_id: String,
    pub sop_name: String,
    pub status: String,
    pub steps: Vec<SopStepProgress>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

pub fn register_tools(suite: &Arc<ModulesSuite>, registry: &mut ToolRegistry) {
    registry.register(Arc::new(GoalManageTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(GoalCompleteTool::new(Arc::clone(suite))));
    registry.register(Arc::new(SopManageTool {
        suite: Arc::clone(suite),
    }));
    registry.register(Arc::new(SopRunUpdateTool {
        suite: Arc::clone(suite),
    }));
}

struct GoalManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for GoalManageTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "goal_manage",
            "Create, list, update status/progress/needs_user/acceptance_criteria, or delete long-running autonomous Goals.",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "list", "update", "resume", "delete"] },
                    "id": { "type": "string" },
                    "title": { "type": "string" },
                    "objective": { "type": "string" },
                    "status": { "type": "string", "enum": ["pending", "running", "paused", "needs_user", "failed"] },
                    "note": { "type": "string" },
                    "needs_user_question": { "type": "string" },
                    "user_answer": { "type": "string" },
                    "acceptance_criteria": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["action"]
            }),
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let action_norm = a.action_lower();
        let action = match action_norm.as_str() {
            "create" | "add" | "new" => "create",
            "list" | "ls" | "get" => "list",
            "update" | "edit" => "update",
            "resume" => "resume",
            "delete" | "remove" => "delete",
            other => return unsupported_action("goal", other),
        };
        let id_arg = a.str_any_trimmed(&["id", "goal_id"]);

        match action {
            "create" => {
                let ts = now_ms();
                let rec = GoalRecord {
                    id: id_arg.map(str::to_string).unwrap_or_else(new_id),
                    title: a.str_trimmed("title").unwrap_or("Untitled Goal").to_string(),
                    objective: a.str_any(&["objective", "description"]).unwrap_or("").to_string(),
                    workspace_root: self.suite.workspace_root.display().to_string(),
                    status: GoalStatus::Pending,
                    progress_notes: Vec::new(),
                    created_at_ms: ts,
                    updated_at_ms: ts,
                    lease_until_ms: None,
                    retry_count: 0,
                    next_retry_at_ms: None,
                    needs_user_question: None,
                    acceptance_criteria: a.str_list("acceptance_criteria"),
                    accepted: false,
                };
                match self.suite.store.insert_module_record(KIND_GOAL, &rec.id, &rec) {
                    Ok(false) => err_tool("goal_exists", format!("Goal {} already exists", rec.id)),
                    Ok(true) => ok_val(&rec, format!("Created goal '{}'", rec.title)),
                    Err(e) => err_tool("goal_error", e.to_string()),
                }
            }
            "list" => list_records_res::<GoalRecord>(&self.suite, KIND_GOAL, "goals", "goal", "goal_error"),
            "update" => {
                let Some(id) = id_arg else {
                    return err_tool("missing_param", "missing 'id'");
                };
                let Ok(Some(mut rec)) = self.suite.get_record::<GoalRecord>(KIND_GOAL, id) else {
                    return err_tool("not_found", format!("goal '{id}' not found"));
                };
                let previous = rec.clone();
                if let Some(title) = a.str_trimmed("title") {
                    rec.title = title.to_string();
                }
                if let Some(objective) = a.str_any(&["objective", "description"]) {
                    rec.objective = objective.to_string();
                }
                if let Some(st) = a.str("status") {
                    match st.trim().to_ascii_lowercase().as_str() {
                        "pending" | "todo" => {
                            rec.status = GoalStatus::Pending;
                            rec.lease_until_ms = None;
                        }
                        "running" | "in_progress" | "active" => {
                            rec.status = GoalStatus::Running;
                            rec.needs_user_question = None;
                        }
                        "needs_user" => {
                            rec.status = GoalStatus::Paused;
                            rec.lease_until_ms = None;
                            rec.needs_user_question = Some(
                                a.str_any(&["needs_user_question", "note"])
                                    .unwrap_or("Additional user input required to proceed.")
                                    .to_string(),
                            );
                        }
                        "paused" => {
                            rec.status = GoalStatus::Paused;
                            rec.lease_until_ms = None;
                        }
                        "completed" | "done" | "complete" => {
                            return err_tool(
                                "goal_acceptance_required",
                                "Declare completion with goal_complete in the active Goal run.",
                            );
                        }
                        "failed" => {
                            rec.status = GoalStatus::Failed;
                            rec.lease_until_ms = None;
                        }
                        other => return err_tool("invalid_status", format!("unrecognized goal status '{other}'")),
                    }
                }
                if let Some(q) = a.str_trimmed("needs_user_question") {
                    rec.needs_user_question = Some(q.to_string());
                    rec.status = GoalStatus::Paused;
                    rec.lease_until_ms = None;
                }
                if args.get("acceptance_criteria").and_then(Value::as_array).is_some() {
                    rec.acceptance_criteria = a.str_list("acceptance_criteria");
                }
                if let Some(note) = a.str("note") {
                    rec.progress_notes.push(note.to_string());
                }
                rec.updated_at_ms = now_ms();
                match self.suite.store.update_module_record(KIND_GOAL, id, |current| {
                    if current != &previous {
                        return false;
                    }
                    *current = rec.clone();
                    true
                }) {
                    Ok(None) => err_tool("goal_changed", "Goal changed concurrently; reload before updating."),
                    Ok(Some(_)) => ok_val(&rec, format!("Updated goal '{}'", rec.title)),
                    Err(e) => err_tool("goal_error", e.to_string()),
                }
            }
            "resume" => {
                let Some(id) = id_arg else {
                    return err_tool("missing_param", "missing 'id'");
                };
                let answer = a.str_any(&["user_answer", "note"]).unwrap_or("");
                match crate::goal_worker::GoalWorker::resume_from_user_input(&self.suite.store, id, answer) {
                    Ok(rec) => ok_val(&rec, format!("Resumed goal '{}'", rec.title)),
                    Err(e) => err_tool("goal_error", e),
                }
            }
            "delete" => {
                let Some(id) = id_arg else {
                    return err_tool("missing_param", "missing 'id'");
                };
                delete_record_res(&self.suite, KIND_GOAL, id, "goal", "goal_error")
            }
            other => unsupported_action("goal", other),
        }
    }
}

/// Per-run receipts for successful, non-management tools. Declarations never mutate Goal status.
#[derive(Default)]
pub(crate) struct GoalRunEvidence {
    pub receipts: std::collections::BTreeMap<String, String>,
    pub declaration: Option<String>,
}

pub struct GoalCompleteTool {
    scope: Option<(GoalRecord, Arc<std::sync::Mutex<GoalRunEvidence>>)>,
}

impl GoalCompleteTool {
    pub fn new(_: Arc<ModulesSuite>) -> Self { Self { scope: None } }

    pub(crate) fn for_run(goal: GoalRecord, evidence: Arc<std::sync::Mutex<GoalRunEvidence>>) -> Self {
        Self { scope: Some((goal, evidence)) }
    }
}

impl ToolHandler for GoalCompleteTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "goal_complete",
            "Declare completion of this Goal. For each frozen criterion cite a successful tool call ID from this worker run. If the ID is hidden, submit the criterion to obtain available_evidence, then retry goal_complete with the matching call_id. When available_evidence is empty, perform the required verification in this run first.",
            json!({
                "type": "object",
                "properties": {
                    "goal_id": { "type": "string", "description": "Target Goal ID" },
                    "summary": { "type": "string", "description": "Final completion summary" },
                    "criteria_results": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "criterion": { "type": "string" },
                                "passed": { "type": "boolean" },
                                "evidence": { "type": "string", "description": "Successful tool call ID from this run" }
                            },
                            "required": ["criterion", "passed"]
                        }
                    },
                    "accepted": { "type": "boolean", "description": "Explicit acceptance override; defaults to true when all criteria pass" }
                },
                "required": ["goal_id", "summary"]
            }),
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let Some(goal_id) = a.str_any_trimmed(&["goal_id", "id"]) else {
            return err_tool("missing_param", "missing 'goal_id'");
        };
        let Some(summary) = a.str_any_trimmed(&["summary", "note", "result", "message"]) else {
            return err_tool("missing_param", "missing 'summary'");
        };
        let Some((rec, evidence)) = &self.scope else {
            return err_tool("goal_run_required", "Only the active Goal worker can declare completion.");
        };
        if rec.id != goal_id {
            return err_tool("goal_run_mismatch", "The Goal belongs to a different run.");
        }
        let mut run = evidence.lock().unwrap_or_else(|e| e.into_inner());
        run.declaration = None;
        let mut passed_count = 0usize;
        let mut failed_count = 0usize;
        let mut passed_criteria_norm = std::collections::HashSet::new();
        if let Some(arr) = args.get("criteria_results").and_then(Value::as_array) {
            for item in arr {
                let crit = item["criterion"].as_str().unwrap_or("").trim();
                let passed = match item.get("passed") {
                    Some(Value::Bool(b)) => *b,
                    Some(Value::String(s)) => matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "pass" | "passed" | "yes" | "1"),
                    _ => item["status"].as_str().is_some_and(|s| matches!(s.trim().to_ascii_lowercase().as_str(), "passed" | "pass" | "true" | "ok")),
                };
                let evidence_id = item["evidence"].as_str().unwrap_or("");
                if !crit.is_empty() && passed && run.receipts.contains_key(evidence_id) {
                    passed_criteria_norm.insert(crit.to_ascii_lowercase());
                }
                if passed {
                    passed_count += 1;
                } else {
                    failed_count += 1;
                }
            }
        }
        let missing_criteria: Vec<String> = rec
            .acceptance_criteria
            .iter()
            .filter(|c| !passed_criteria_norm.contains(&c.trim().to_ascii_lowercase()))
            .cloned()
            .collect();
        let accepted = missing_criteria.is_empty()
            && failed_count == 0
            && !run.receipts.is_empty()
            && args.get("accepted").and_then(Value::as_bool) != Some(false);
        if accepted {
            let mut note = summary.to_owned();
            if let Some(results) = args.get("criteria_results").and_then(Value::as_array) {
                for item in results {
                    if let (Some(criterion), Some(receipt)) = (item["criterion"].as_str(), item["evidence"].as_str()) {
                        if run.receipts.contains_key(receipt) {
                            note.push_str(&format!("\n{criterion} [{receipt}]"));
                        }
                    }
                }
            }
            run.declaration = Some(note);
        }
        let mut result = json!({
            "goal_id": goal_id, "accepted": accepted, "criteria_passed": passed_count,
            "criteria_failed": failed_count, "missing_criteria": missing_criteria
        });
        if !accepted {
            result["available_evidence"] = run
                .receipts
                .iter()
                .take(32)
                .map(|(id, tool)| json!({"call_id": id, "tool": tool}))
                .collect::<Vec<_>>()
                .into();
        }
        ok_json(
            result,
            if accepted { "Goal completion declared" } else { "Goal requires successful tool evidence" },
        )
    }
}

struct SopManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for SopManageTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "sop_manage",
            "Create, list, or delete reusable Standard Operating Procedures (SOPs).",
            json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "list", "delete"] },
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "description": { "type": "string" },
                    "steps": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["action"]
            }),
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let action_norm = a.action_lower();
        let action = match action_norm.as_str() {
            "create" | "add" | "new" => "create",
            "list" | "ls" | "get" => "list",
            "delete" | "remove" => "delete",
            other => return unsupported_action("sop", other),
        };
        let id_arg = a.str_any_trimmed(&["id", "sop_id"]);

        match action {
            "create" => {
                let rec = SopRecord {
                    id: id_arg.map(str::to_string).unwrap_or_else(new_id),
                    name: a.str_any_trimmed(&["name", "title"]).unwrap_or("Untitled SOP").to_string(),
                    description: a.str_or("description", "").to_string(),
                    steps: args
                        .get("steps")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter_map(|x| match x {
                                    Value::String(s) => {
                                        let t = s.trim();
                                        (!t.is_empty()).then(|| t.to_string())
                                    }
                                    Value::Object(_) => Args(x)
                                        .str_any_trimmed(&["title", "name", "step", "text", "description"])
                                        .map(str::to_string),
                                    _ => None,
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    updated_at_ms: now_ms(),
                };
                upsert_record_res(&self.suite, KIND_SOP, &rec.id, &rec, format!("Saved SOP '{}'", rec.name), "sop_error")
            }
            "list" => list_records_res::<SopRecord>(&self.suite, KIND_SOP, "sops", "SOP", "sop_error"),
            "delete" => {
                let Some(id) = id_arg else {
                    return err_tool("missing_param", "missing 'id'");
                };
                delete_record_res(&self.suite, KIND_SOP, id, "SOP", "sop_error")
            }
            other => unsupported_action("sop", other),
        }
    }
}

/// Persist and update step-by-step progress of an SOP execution run (`sop_run_update`).
pub struct SopRunUpdateTool {
    suite: Arc<ModulesSuite>,
}

impl SopRunUpdateTool {
    pub fn new(suite: Arc<ModulesSuite>) -> Self {
        Self { suite }
    }
}

fn derive_sop_run_status(steps: &[SopStepProgress]) -> String {
    if steps.is_empty() {
        "pending".into()
    } else if steps.iter().any(|s| s.status == "failed") {
        "failed".into()
    } else if steps.iter().all(|s| matches!(s.status.as_str(), "completed" | "skipped")) {
        "completed".into()
    } else if steps.iter().any(|s| matches!(s.status.as_str(), "running" | "completed" | "skipped")) {
        "running".into()
    } else {
        "pending".into()
    }
}

impl ToolHandler for SopRunUpdateTool {
    fn spec(&self) -> ToolSpec {
        deferred_spec(
            "sop_run_update",
            "Create or update step progress (pending|running|completed|skipped|failed) for an SOP run in SQLite.",
            json!({
                "type": "object",
                "properties": {
                    "run_id": { "type": "string", "description": "Existing SOP run ID (omit to start a new run from sop_id)" },
                    "sop_id": { "type": "string", "description": "SOP record ID (required when creating a new run)" },
                    "step_index": { "type": "integer", "minimum": 0, "description": "Zero-based step index to update" },
                    "status": { "type": "string", "enum": ["pending", "running", "completed", "skipped", "failed"] },
                    "note": { "type": "string" }
                },
                "required": ["step_index", "status"]
            }),
            CapabilityDomain::System,
            false,
        )
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let a = Args(&args);
        let status_raw = match a.req_str("status") {
            Ok(v) => v,
            Err(e) => return e,
        };
        let status = match status_raw.trim().to_ascii_lowercase().as_str() {
            "pending" | "todo" => "pending",
            "running" | "in_progress" | "active" => "running",
            "completed" | "done" | "complete" => "completed",
            "skipped" | "skip" => "skipped",
            "failed" | "fail" | "error" => "failed",
            _ => {
                return err_tool(
                    "invalid_status",
                    format!("invalid step status '{status_raw}'; expected pending|running|completed|skipped|failed"),
                );
            }
        }
        .to_string();
        let Some(step_index) = ["step_index", "step", "index"].iter().find_map(|k| {
            args.get(*k).and_then(|v| match v {
                Value::Number(n) => n.as_u64().map(|u| u as usize),
                Value::String(s) => s.trim().parse::<usize>().ok(),
                _ => None,
            })
        }) else {
            return err_tool("missing_param", "missing 'step_index'");
        };
        let note = a.str("note").map(str::to_string);
        let ts = now_ms();

        let mut run = if let Some(run_id) = a.str_trimmed("run_id") {
            match self.suite.get_record::<SopRunRecord>(KIND_SOP_RUN, run_id) {
                Ok(Some(existing)) => existing,
                Ok(None) => return err_tool("not_found", format!("SOP run '{run_id}' not found")),
                Err(e) => return err_tool("sop_error", e.to_string()),
            }
        } else {
            let Some(sop_id) = a.str_trimmed("sop_id") else {
                return err_tool("missing_param", "provide either 'run_id' or 'sop_id'");
            };
            let Ok(Some(sop)) = self.suite.get_record::<SopRecord>(KIND_SOP, sop_id) else {
                return err_tool("not_found", format!("SOP '{sop_id}' not found"));
            };
            let steps = sop
                .steps
                .iter()
                .enumerate()
                .map(|(i, title)| SopStepProgress {
                    index: i,
                    title: title.clone(),
                    status: "pending".into(),
                    note: None,
                    updated_at_ms: ts,
                })
                .collect();
            SopRunRecord {
                id: new_id(),
                sop_id: sop.id,
                sop_name: sop.name,
                status: "pending".into(),
                steps,
                created_at_ms: ts,
                updated_at_ms: ts,
            }
        };

        if step_index >= run.steps.len() {
            return err_tool(
                "invalid_step_index",
                format!("step_index {step_index} out of bounds for SOP '{}' ({} step(s))", run.sop_name, run.steps.len()),
            );
        }

        run.steps[step_index].status = status.clone();
        if note.is_some() {
            run.steps[step_index].note = note;
        }
        run.steps[step_index].updated_at_ms = ts;
        run.status = derive_sop_run_status(&run.steps);
        run.updated_at_ms = ts;

        upsert_record_res(
            &self.suite,
            KIND_SOP_RUN,
            &run.id,
            &run,
            format!("Updated SOP run '{}' step {} -> {} (run status: {})", run.id, step_index, status, run.status),
            "sop_error",
        )
    }
}
