// SPDX-License-Identifier: Apache-2.0
//! Autonomous Goals and Standard Operating Procedures (SOPs) module.
//! Includes extended `GoalRecord` durability fields (`lease_until_ms`, `retry_count`,
//! `next_retry_at_ms`, `needs_user_question`, `acceptance_criteria`, `accepted`),
//! `goal_complete` acceptance verification, and `sop_run_update` step progress persistence.

use std::sync::Arc;

use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    new_id, now_ms, CapabilityDomain, GoalStatus, SopRecord, ToolExecutionResult, ToolSchema,
    ToolSpec, ToolTier,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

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
        ToolSpec {
            schema: ToolSchema {
                name: "goal_manage".into(),
                description: "Create, list, update status/progress/needs_user/acceptance_criteria, or delete long-running autonomous Goals.".into(),
                parameters: json!({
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
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let action_norm = args
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_ascii_lowercase();
        let action = match action_norm.as_str() {
            "create" | "add" | "new" => "create",
            "list" | "ls" | "get" => "list",
            "update" | "edit" => "update",
            "resume" => "resume",
            "delete" | "remove" => "delete",
            other => {
                return ToolExecutionResult::err_structured(
                    "invalid_action",
                    format!("unsupported goal action '{other}'"),
                    None,
                );
            }
        };
        let id_arg = args
            .get("id")
            .or_else(|| args.get("goal_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match action {
            "create" => {
                let ts = now_ms();
                let acceptance_criteria = args
                    .get("acceptance_criteria")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|x| x.as_str().map(ToString::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                let rec = GoalRecord {
                    id: id_arg.map(ToString::to_string).unwrap_or_else(new_id),
                    title: args
                        .get("title")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Untitled Goal")
                        .to_string(),
                    objective: args
                        .get("objective")
                        .or_else(|| args.get("description"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    workspace_root: self.suite.workspace_root.display().to_string(),
                    status: GoalStatus::Pending,
                    progress_notes: Vec::new(),
                    created_at_ms: ts,
                    updated_at_ms: ts,
                    lease_until_ms: None,
                    retry_count: 0,
                    next_retry_at_ms: None,
                    needs_user_question: None,
                    acceptance_criteria,
                    accepted: false,
                };
                match self.suite.store.insert_module_record(KIND_GOAL, &rec.id, &rec) {
                    Ok(false) => ToolExecutionResult::err_structured("goal_exists", format!("Goal {} already exists", rec.id), None),
                    Ok(true) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&rec).unwrap_or(json!({})),
                        format!("Created goal '{}'", rec.title),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("goal_error", e.to_string(), None),
                }
            }
            "list" => match self.suite.list_records::<GoalRecord>(KIND_GOAL) {
                Ok(items) => {
                    let count = items.len();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "goals": items}),
                        format!("Listed {count} goal(s)"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("goal_error", e.to_string(), None),
            },
            "update" => {
                let Some(id) = id_arg else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'id'", None);
                };
                let Ok(Some(mut rec)) = self.suite.get_record::<GoalRecord>(KIND_GOAL, id) else {
                    return ToolExecutionResult::err_structured(
                        "not_found",
                        format!("goal '{id}' not found"),
                        None,
                    );
                };
                let previous = rec.clone();
                if let Some(title) = args
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    rec.title = title.to_string();
                }
                if let Some(objective) = args
                    .get("objective")
                    .or_else(|| args.get("description"))
                    .and_then(|v| v.as_str())
                {
                    rec.objective = objective.to_string();
                }
                if let Some(st) = args.get("status").and_then(|v| v.as_str()) {
                    let norm_st = st.trim().to_ascii_lowercase();
                    match norm_st.as_str() {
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
                            let q = args
                                .get("needs_user_question")
                                .or_else(|| args.get("note"))
                                .and_then(|v| v.as_str())
                                .unwrap_or("Additional user input required to proceed.");
                            rec.needs_user_question = Some(q.to_string());
                        }
                        "paused" => {
                            rec.status = GoalStatus::Paused;
                            rec.lease_until_ms = None;
                        }
                        "completed" | "done" | "complete" => {
                            return ToolExecutionResult::err_structured("goal_acceptance_required",
                                "Declare completion with goal_complete in the active Goal run.", None);
                        }
                        "failed" => {
                            rec.status = GoalStatus::Failed;
                            rec.lease_until_ms = None;
                        }
                        other => {
                            return ToolExecutionResult::err_structured(
                                "invalid_status",
                                format!("unrecognized goal status '{other}'"),
                                None,
                            );
                        }
                    }
                }
                if let Some(q) = args.get("needs_user_question").and_then(|v| v.as_str()) {
                    if !q.trim().is_empty() {
                        rec.needs_user_question = Some(q.trim().to_string());
                        rec.status = GoalStatus::Paused;
                        rec.lease_until_ms = None;
                    }
                }
                if let Some(arr) = args.get("acceptance_criteria").and_then(|v| v.as_array()) {
                    rec.acceptance_criteria = arr
                        .iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect();
                }
                if let Some(note) = args.get("note").and_then(|v| v.as_str()) {
                    rec.progress_notes.push(note.to_string());
                }
                rec.updated_at_ms = now_ms();
                match self.suite.store.update_module_record(KIND_GOAL, id, |current| {
                    if current != &previous { return false; }
                    *current = rec.clone();
                    true
                }) {
                    Ok(None) => ToolExecutionResult::err_structured("goal_changed", "Goal changed concurrently; reload before updating.", None),
                    Ok(Some(_)) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&rec).unwrap_or(json!({})),
                        format!("Updated goal '{}'", rec.title),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("goal_error", e.to_string(), None),
                }
            }
            "resume" => {
                let Some(id) = id_arg else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'id'", None);
                };
                let answer = args
                    .get("user_answer")
                    .or_else(|| args.get("note"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                match crate::goal_worker::GoalWorker::resume_from_user_input(
                    &self.suite.store,
                    id,
                    answer,
                ) {
                    Ok(rec) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&rec).unwrap_or(json!({})),
                        format!("Resumed goal '{}'", rec.title),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("goal_error", e, None),
                }
            }
            "delete" => {
                let Some(id) = id_arg else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'id'", None);
                };
                match self.suite.delete_record(KIND_GOAL, id) {
                    Ok(deleted) => ToolExecutionResult::ok_structured(
                        json!({"id": id, "deleted": deleted}),
                        format!("Deleted goal '{id}'"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("goal_error", e.to_string(), None),
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_action",
                format!("unsupported goal action '{other}'"),
                None,
            ),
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
        ToolSpec {
            schema: ToolSchema {
                name: "goal_complete".into(),
                description: "Declare completion of this Goal. For each frozen criterion cite a successful tool call ID from this worker run. If the ID is hidden, submit the criterion to obtain available_evidence, then retry goal_complete with the matching call_id. When available_evidence is empty, perform the required verification in this run first.".into(),
                parameters: json!({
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
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(goal_id) = args
            .get("goal_id")
            .or_else(|| args.get("id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'goal_id'", None);
        };
        let Some(summary) = args
            .get("summary")
            .or_else(|| args.get("note"))
            .or_else(|| args.get("result"))
            .or_else(|| args.get("message"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'summary'", None);
        };
        let Some((rec, evidence)) = &self.scope else {
            return ToolExecutionResult::err_structured("goal_run_required", "Only the active Goal worker can declare completion.", None);
        };
        if rec.id != goal_id {
            return ToolExecutionResult::err_structured("goal_run_mismatch", "The Goal belongs to a different run.", None);
        }
        let mut run = evidence.lock().unwrap_or_else(|e| e.into_inner());
        run.declaration = None;
        let mut passed_count = 0usize;
        let mut failed_count = 0usize;
        let mut passed_criteria_norm = std::collections::HashSet::new();
        if let Some(arr) = args.get("criteria_results").and_then(|v| v.as_array()) {
            for item in arr {
                let crit = item
                    .get("criterion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim();
                let passed = match item.get("passed") {
                    Some(Value::Bool(b)) => *b,
                    Some(Value::String(s)) => matches!(
                        s.trim().to_ascii_lowercase().as_str(),
                        "true" | "pass" | "passed" | "yes" | "1"
                    ),
                    _ => item
                        .get("status")
                        .and_then(|v| v.as_str())
                        .is_some_and(|s| {
                            matches!(
                                s.trim().to_ascii_lowercase().as_str(),
                                "passed" | "pass" | "true" | "ok"
                            )
                        }),
                };
                let evidence = item.get("evidence").and_then(|v| v.as_str()).unwrap_or("");
                if !crit.is_empty() {
                    if passed && run.receipts.contains_key(evidence) {
                        passed_criteria_norm.insert(crit.to_ascii_lowercase());
                    }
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
        let accepted = missing_criteria.is_empty() && failed_count == 0 && !run.receipts.is_empty()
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
            // Some model protocols hide call IDs from the model. Let it cite its own
            // successful work on retry without re-running the tool for a new receipt.
            result["available_evidence"] = run.receipts.iter().take(32)
                .map(|(id, tool)| json!({"call_id": id, "tool": tool}))
                .collect::<Vec<_>>().into();
        }
        ToolExecutionResult::ok_structured(result, if accepted { "Goal completion declared" } else { "Goal requires successful tool evidence" })

    }
}

struct SopManageTool {
    suite: Arc<ModulesSuite>,
}

impl ToolHandler for SopManageTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "sop_manage".into(),
                description: "Create, list, or delete reusable Standard Operating Procedures (SOPs).".into(),
                parameters: json!({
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
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let action_norm = args
            .get("action")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or("")
            .to_ascii_lowercase();
        let action = match action_norm.as_str() {
            "create" | "add" | "new" => "create",
            "list" | "ls" | "get" => "list",
            "delete" | "remove" => "delete",
            other => {
                return ToolExecutionResult::err_structured(
                    "invalid_action",
                    format!("unsupported sop action '{other}'"),
                    None,
                );
            }
        };
        let id_arg = args
            .get("id")
            .or_else(|| args.get("sop_id"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        match action {
            "create" => {
                let rec = SopRecord {
                    id: id_arg.map(ToString::to_string).unwrap_or_else(new_id),
                    name: args
                        .get("name")
                        .or_else(|| args.get("title"))
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Untitled SOP")
                        .to_string(),
                    description: args
                        .get("description")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    steps: args
                        .get("steps")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|x| match x {
                                    Value::String(s) => {
                                        let t = s.trim();
                                        (!t.is_empty()).then(|| t.to_string())
                                    }
                                    Value::Object(_) => ["title", "name", "step", "text", "description"]
                                        .iter()
                                        .find_map(|k| {
                                            x.get(*k)
                                                .and_then(|v| v.as_str())
                                                .map(str::trim)
                                                .filter(|s| !s.is_empty())
                                                .map(ToString::to_string)
                                        }),
                                    _ => None,
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    updated_at_ms: now_ms(),
                };
                match self.suite.upsert_record(KIND_SOP, &rec.id, &rec) {
                    Ok(()) => ToolExecutionResult::ok_structured(
                        serde_json::to_value(&rec).unwrap_or(json!({})),
                        format!("Saved SOP '{}'", rec.name),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("sop_error", e.to_string(), None),
                }
            }
            "list" => match self.suite.list_records::<SopRecord>(KIND_SOP) {
                Ok(items) => {
                    let count = items.len();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "sops": items}),
                        format!("Listed {count} SOP(s)"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("sop_error", e.to_string(), None),
            },
            "delete" => {
                let Some(id) = id_arg else {
                    return ToolExecutionResult::err_structured("missing_param", "missing 'id'", None);
                };
                match self.suite.delete_record(KIND_SOP, id) {
                    Ok(deleted) => ToolExecutionResult::ok_structured(
                        json!({"id": id, "deleted": deleted}),
                        format!("Deleted SOP '{id}'"),
                    ),
                    Err(e) => ToolExecutionResult::err_structured("sop_error", e.to_string(), None),
                }
            }
            other => ToolExecutionResult::err_structured(
                "invalid_action",
                format!("unsupported sop action '{other}'"),
                None,
            ),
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
        return "pending".into();
    }
    if steps.iter().any(|s| s.status == "failed") {
        return "failed".into();
    }
    if steps
        .iter()
        .all(|s| s.status == "completed" || s.status == "skipped")
    {
        return "completed".into();
    }
    if steps
        .iter()
        .any(|s| s.status == "running" || s.status == "completed" || s.status == "skipped")
    {
        return "running".into();
    }
    "pending".into()
}

impl ToolHandler for SopRunUpdateTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "sop_run_update".into(),
                description: "Create or update step progress (pending|running|completed|skipped|failed) for an SOP run in SQLite.".into(),
                parameters: json!({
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
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: false,
        }
    }

    fn execute(&self, _ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(status_raw) = args.get("status").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'status'", None);
        };
        let status = match status_raw.trim().to_ascii_lowercase().as_str() {
            "pending" | "todo" => "pending".to_string(),
            "running" | "in_progress" | "active" => "running".to_string(),
            "completed" | "done" | "complete" => "completed".to_string(),
            "skipped" | "skip" => "skipped".to_string(),
            "failed" | "fail" | "error" => "failed".to_string(),
            _ => {
                return ToolExecutionResult::err_structured(
                    "invalid_status",
                    format!(
                        "invalid step status '{status_raw}'; expected pending|running|completed|skipped|failed"
                    ),
                    None,
                );
            }
        };
        let Some(step_index) = ["step_index", "step", "index"].iter().find_map(|k| {
            args.get(*k).and_then(|v| match v {
                Value::Number(n) => n.as_u64().map(|u| u as usize),
                Value::String(s) => s.trim().parse::<usize>().ok(),
                _ => None,
            })
        }) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'step_index'", None);
        };
        let note = args
            .get("note")
            .and_then(|v| v.as_str())
            .map(ToString::to_string);
        let ts = now_ms();

        let mut run = if let Some(run_id) = args
            .get("run_id")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            match self.suite.get_record::<SopRunRecord>(KIND_SOP_RUN, run_id) {
                Ok(Some(existing)) => existing,
                Ok(None) => {
                    return ToolExecutionResult::err_structured(
                        "not_found",
                        format!("SOP run '{run_id}' not found"),
                        None,
                    );
                }
                Err(e) => {
                    return ToolExecutionResult::err_structured("sop_error", e.to_string(), None);
                }
            }
        } else {
            let Some(sop_id) = args
                .get("sop_id")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return ToolExecutionResult::err_structured(
                    "missing_param",
                    "provide either 'run_id' or 'sop_id'",
                    None,
                );
            };
            let Ok(Some(sop)) = self.suite.get_record::<SopRecord>(KIND_SOP, sop_id) else {
                return ToolExecutionResult::err_structured(
                    "not_found",
                    format!("SOP '{sop_id}' not found"),
                    None,
                );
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
            return ToolExecutionResult::err_structured(
                "invalid_step_index",
                format!(
                    "step_index {step_index} out of bounds for SOP '{}' ({} step(s))",
                    run.sop_name,
                    run.steps.len()
                ),
                None,
            );
        }

        run.steps[step_index].status = status.clone();
        if note.is_some() {
            run.steps[step_index].note = note;
        }
        run.steps[step_index].updated_at_ms = ts;
        run.status = derive_sop_run_status(&run.steps);
        run.updated_at_ms = ts;

        match self.suite.upsert_record(KIND_SOP_RUN, &run.id, &run) {
            Ok(()) => ToolExecutionResult::ok_structured(
                serde_json::to_value(&run).unwrap_or(json!({})),
                format!(
                    "Updated SOP run '{}' step {} -> {} (run status: {})",
                    run.id, step_index, status, run.status
                ),
            ),
            Err(e) => ToolExecutionResult::err_structured("sop_error", e.to_string(), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nola_store::Store;

    #[test]
    fn goal_complete_and_sop_run_update_persist_structured_state() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None));
        let mut reg = ToolRegistry::default();
        register_tools(&suite, &mut reg);
        let ctx = ToolContext::new(dir.path());

        // Create goal with acceptance criteria
        let created = reg.execute(
            "goal_manage",
            &ctx,
            json!({
                "action": "create",
                "id": "goal-42",
                "title": "Ship RAG",
                "objective": "Index and search local docs",
                "acceptance_criteria": ["Index folder", "Search hits"]
            }),
        );
        assert!(!created.is_error);

        // Verify backward-compatible deserialization as nola_types::GoalRecord!
        let base_rec: nola_types::GoalRecord =
            store.get_module_record(KIND_GOAL, "goal-42").unwrap().unwrap();
        assert_eq!(base_rec.title, "Ship RAG");

        let evidence = Arc::new(std::sync::Mutex::new(GoalRunEvidence::default()));
        evidence.lock().unwrap().receipts.extend([("call_index".into(), "codebase_index".into()),
                                                   ("call_search".into(), "document_search".into())]);
        reg.register(Arc::new(GoalCompleteTool::for_run(suite.get_record(KIND_GOAL, "goal-42").unwrap().unwrap(), evidence.clone())));
        // Completion declares evidence without changing the Goal before the run finishes.
        let completed = reg.execute(
            "goal_complete",
            &ctx,
            json!({
                "goal_id": "goal-42",
                "summary": "All RAG checks verified",
                "criteria_results": [
                    {"criterion": "Index folder", "passed": true, "evidence": "call_index"},
                    {"criterion": "Search hits", "passed": true, "evidence": "call_search"}
                ]
            }),
        );
        assert!(!completed.is_error);
        let reloaded: GoalRecord = store.get_module_record(KIND_GOAL, "goal-42").unwrap().unwrap();
        assert!(!reloaded.accepted);
        assert_eq!(reloaded.status, GoalStatus::Pending);
        assert!(evidence.lock().unwrap().declaration.is_some());

        // Create SOP and track step progress via sop_run_update
        let sop = reg.execute(
            "sop_manage",
            &ctx,
            json!({
                "action": "create",
                "id": "sop-deploy",
                "name": "Deploy Checklist",
                "steps": ["Run tests", "Build release"]
            }),
        );
        assert!(!sop.is_error);

        let r1 = reg.execute(
            "sop_run_update",
            &ctx,
            json!({"sop_id": "sop-deploy", "step_index": 0, "status": "completed", "note": "green"}),
        );
        assert!(!r1.is_error);
        let run_id = r1.payload.to_model_value()["id"].as_str().unwrap().to_string();
        assert_eq!(r1.payload.to_model_value()["status"], "running");

        let r2 = reg.execute(
            "sop_run_update",
            &ctx,
            json!({"run_id": run_id, "step_index": 1, "status": "completed"}),
        );
        assert!(!r2.is_error);
        assert_eq!(r2.payload.to_model_value()["status"], "completed");
    }

    #[test]
    fn goal_complete_rejects_omitted_criteria_and_update_validates_status_and_fields() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None));
        let mut reg = ToolRegistry::default();
        register_tools(&suite, &mut reg);
        let ctx = ToolContext::new(dir.path());

        reg.execute(
            "goal_manage",
            &ctx,
            json!({
                "action": "create",
                "id": "goal-strict",
                "title": "Initial Title",
                "objective": "Initial Obj",
                "acceptance_criteria": ["Criterion A", "Criterion B"]
            }),
        );

        // Update title & objective
        let upd = reg.execute(
            "goal_manage",
            &ctx,
            json!({
                "action": "update",
                "id": "goal-strict",
                "title": "Updated Title",
                "objective": "Updated Obj",
                "status": "running"
            }),
        );
        assert!(!upd.is_error);
        let rec: GoalRecord = store.get_module_record(KIND_GOAL, "goal-strict").unwrap().unwrap();
        assert_eq!(rec.title, "Updated Title");
        assert_eq!(rec.objective, "Updated Obj");
        assert_eq!(rec.status, GoalStatus::Running);

        // Unrecognized status returns error and does NOT reset to Pending
        let bad = reg.execute(
            "goal_manage",
            &ctx,
            json!({"action": "update", "id": "goal-strict", "status": "bogus_state"}),
        );
        assert!(bad.is_error);
        let rec_after_bad: GoalRecord = store.get_module_record(KIND_GOAL, "goal-strict").unwrap().unwrap();
        assert_eq!(rec_after_bad.status, GoalStatus::Running);

        let evidence = Arc::new(std::sync::Mutex::new(GoalRunEvidence::default()));
        evidence.lock().unwrap().receipts.insert("call_a".into(), "read_file".into());
        reg.register(Arc::new(GoalCompleteTool::for_run(rec_after_bad, evidence)));
        // Missing criteria_results must NOT rubber-stamp Completed
        let incomplete1 = reg.execute(
            "goal_complete",
            &ctx,
            json!({"goal_id": "goal-strict", "summary": "Tried to skip"}),
        );
        assert!(!incomplete1.is_error);
        let v1 = incomplete1.payload.to_model_value();
        assert_eq!(v1["accepted"], false);
        assert_eq!(v1["missing_criteria"].as_array().unwrap().len(), 2);
        assert_eq!(v1["available_evidence"], json!([{"call_id":"call_a","tool":"read_file"}]));

        // Partial criteria_results (omitting Criterion B) must also reject completion
        let incomplete2 = reg.execute(
            "goal_complete",
            &ctx,
            json!({
                "goal_id": "goal-strict",
                "summary": "Only A checked",
                "criteria_results": [{"criterion": "Criterion A", "passed": true, "evidence":"call_a"}]
            }),
        );
        let v2 = incomplete2.payload.to_model_value();
        assert_eq!(v2["accepted"], false);
        assert_eq!(v2["missing_criteria"], json!(["Criterion B"]));
    }

    #[test]
    fn goal_and_sop_tools_forgive_weak_model_parameter_variants() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let suite = Arc::new(ModulesSuite::new(store.clone(), dir.path().to_path_buf(), None));
        let mut reg = ToolRegistry::default();
        register_tools(&suite, &mut reg);
        let ctx = ToolContext::new(dir.path());

        // goal_manage: add -> create, goal_id, description alias
        let created = reg.execute(
            "goal_manage",
            &ctx,
            json!({
                "action": " ADD ",
                "goal_id": "g-weak",
                "title": "Weak Goal",
                "description": "Verify aliases",
                "acceptance_criteria": ["Check 1", "Check 2"]
            }),
        );
        assert!(!created.is_error);
        assert_eq!(created.payload.to_model_value()["objective"], "Verify aliases");

        // goal_manage: edit -> update, in_progress -> running, ls -> list
        let upd = reg.execute(
            "goal_manage",
            &ctx,
            json!({"action": "edit", "goal_id": "g-weak", "status": "in_progress"}),
        );
        assert!(!upd.is_error);
        assert_eq!(upd.payload.to_model_value()["status"], "running");

        let listed = reg.execute("goal_manage", &ctx, json!({"action": "ls"}));
        assert!(!listed.is_error);
        assert_eq!(listed.payload.to_model_value()["count"], 1);

        let evidence = Arc::new(std::sync::Mutex::new(GoalRunEvidence::default()));
        evidence.lock().unwrap().receipts.insert("call_check".into(), "read_file".into());
        reg.register(Arc::new(GoalCompleteTool::for_run(suite.get_record(KIND_GOAL, "g-weak").unwrap().unwrap(), evidence)));
        // goal_complete: note alias, string "passed" and status: "passed"
        let comp = reg.execute(
            "goal_complete",
            &ctx,
            json!({
                "id": "g-weak",
                "note": "Everything verified",
                "criteria_results": [
                    {"criterion": "Check 1", "passed": "passed", "evidence":"call_check"},
                    {"criterion": "Check 2", "status": "passed", "evidence":"call_check"}
                ]
            }),
        );
        assert!(!comp.is_error);
        assert_eq!(comp.payload.to_model_value()["accepted"], true);

        // goal_manage: remove -> delete
        let del = reg.execute("goal_manage", &ctx, json!({"action": "remove", "goal_id": "g-weak"}));
        assert!(!del.is_error);
        assert_eq!(del.payload.to_model_value()["deleted"], true);

        // sop_manage: new -> create, sop_id, title alias, object step titles
        let sop = reg.execute(
            "sop_manage",
            &ctx,
            json!({
                "action": "new",
                "sop_id": "sop-weak",
                "title": "Release SOP",
                "steps": [{"title": "Build"}, "Verify"]
            }),
        );
        assert!(!sop.is_error);
        assert_eq!(sop.payload.to_model_value()["name"], "Release SOP");
        assert_eq!(sop.payload.to_model_value()["steps"], json!(["Build", "Verify"]));

        // sop_run_update: numeric string step + done status alias
        let r1 = reg.execute(
            "sop_run_update",
            &ctx,
            json!({"sop_id": "sop-weak", "step": "0", "status": "done"}),
        );
        assert!(!r1.is_error);
        let run_id = r1.payload.to_model_value()["id"].as_str().unwrap().to_string();
        assert_eq!(r1.payload.to_model_value()["status"], "running");

        let r2 = reg.execute(
            "sop_run_update",
            &ctx,
            json!({"run_id": run_id, "index": 1, "status": "complete"}),
        );
        assert!(!r2.is_error);
        assert_eq!(r2.payload.to_model_value()["status"], "completed");
    }
}
