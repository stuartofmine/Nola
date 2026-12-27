// SPDX-License-Identifier: AGPL-3.0-only
//! Conversation goals are owned by a session. The worker's durable record
//! supplies execution state. The binding holds the user's control revision.
use crate::json_args::JsonValueExt;
use crate::web_api::ms_to_rfc3339;
use nola_modules::{ExtendedGoalRecord, ModulesSuite};
use nola_store::db::StoreSnapshot;
use nola_store::{Store, StoreError};
use nola_types::{new_id, now_ms, sha256_hex, GoalStatus};
use serde_json::{json, Value};

pub(crate) struct GoalSnapshot {
    pub current: Value,
    pub projection: Value,
}

fn state(binding: &Value, record: &ExtendedGoalRecord) -> &'static str {
    match record.status {
        GoalStatus::Failed if binding["cancelled"] == true => "cancelled",
        GoalStatus::Pending if record.next_retry_at_ms.is_some() => "scheduled",
        GoalStatus::Pending => "pending",
        GoalStatus::Running => "running",
        GoalStatus::Paused if record.is_needs_user() => "needs_user",
        GoalStatus::Paused => "paused",
        GoalStatus::Completed => "completed",
        GoalStatus::Failed => "failed",
    }
}

fn current(mut binding: Value, record: &ExtendedGoalRecord) -> Result<Value, StoreError> {
    let status = state(&binding, record);
    if let (Some(object), Value::Object(fields)) =
        (binding.as_object_mut(), serde_json::to_value(record)?)
    {
        // Earlier v2 bindings included a copy of the worker record. Absent
        // optional values must not revive an expired lease, timer or question.
        for key in ["lease_until_ms", "next_retry_at_ms", "needs_user_question"] {
            object.remove(key);
        }
        object.extend(fields);
    }
    binding["description"] = json!(record.objective);
    binding["controlState"] = json!(status);
    binding["updatedAt"] = json!(ms_to_rfc3339(record.updated_at_ms));
    binding["next_wake_at_epoch_ms"] = json!(record.next_retry_at_ms);
    Ok(binding)
}

fn ledger(view: &StoreSnapshot<'_>, owner: &str) -> Result<Value, StoreError> {
    let operations = view
        .get_kv(&format!("conv_goal_ops:{owner}"))?
        .unwrap_or_else(|| json!({}));
    if !operations.is_object() {
        return Err(StoreError::Other("invalid_goal_operation_ledger".into()));
    }
    Ok(operations)
}

fn revision(goal: &Value, operations: &Value) -> u64 {
    let latest = operations
        .as_object()
        .into_iter()
        .flat_map(|ops| ops.values())
        .filter_map(|op| op["goal_revision"].as_u64())
        .max()
        .unwrap_or(0);
    goal["revision"].as_u64().unwrap_or(0).max(latest)
}

fn project(goal: &Value, operations: Value) -> Value {
    let revision = revision(goal, &operations);
    let Some(id) = goal.str_non_empty(&["id"]) else {
        return json!({
            "active":null, "revision":revision, "control_generation":0, "control_token":null,
            "can_submit":true, "can_pause":false, "can_resume":false, "can_cancel":false,
            "applied_operations":operations
        });
    };
    let status = goal.str_or(&["controlState", "status"], "pending");
    let terminal = matches!(status, "completed" | "cancelled" | "failed");
    let paused = matches!(status, "paused" | "needs_user");
    let token = goal.str_non_empty(&["control_token"]);
    let controllable = !terminal && token.is_some();
    let mut requirements = serde_json::Map::new();
    for (index, description) in goal
        .arr_any(&["acceptance_criteria"])
        .into_iter()
        .flatten()
        .enumerate()
    {
        let Some(text) = description
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let key = format!("{id}:requirement:{index}");
        let status = if status == "completed" && goal["accepted"] == true {
            "verified"
        } else {
            "pending"
        };
        requirements.insert(
            key.clone(),
            json!({"id":key, "description":text, "status":status}),
        );
    }
    let mut entries = Vec::new();
    if let Some(notes) = goal.arr_any(&["progress_notes"]) {
        for (index, note) in notes
            .iter()
            .enumerate()
            .skip(notes.len().saturating_sub(64))
        {
            if let Some(text) = note.as_str().filter(|s| !s.trim().is_empty()) {
                entries.push(json!({"id":format!("{id}:note:{index}"), "content":text}));
            }
        }
    }
    if let Some(question) = goal
        .str_non_empty(&["needs_user_question"])
        .filter(|_| status == "needs_user")
    {
        entries.push(
            json!({"id":format!("{id}:question"), "content":question, "progress":"needs_user"}),
        );
    }
    json!({
        "active": {
            "id": id, "objective": goal.str_or(&["objective","description","title"], ""),
            "constraints": goal.arr_any(&["constraints"]).cloned().unwrap_or_default(),
            "status": status, "next_wake_at_epoch_ms": goal["next_wake_at_epoch_ms"],
            "requirements": requirements, "work": {"entries":entries}
        },
        "revision": revision.max(1),
        "control_generation": goal["control_generation"].as_u64().unwrap_or(revision.max(1)),
        "control_token": token, "can_submit": terminal,
        "can_pause": controllable && !paused, "can_resume": controllable && paused,
        "can_cancel": controllable, "applied_operations":operations
    })
}

fn read_current(view: &StoreSnapshot<'_>, owner: &str) -> Result<Value, StoreError> {
    let binding = view
        .get_kv(&format!("conv_goal:{owner}"))?
        .unwrap_or(Value::Null);
    let Some(id) = binding.str_non_empty(&["id"]) else {
        return Ok(Value::Null);
    };
    if !view.goal_belongs_to(owner, id, &binding)? {
        return Ok(Value::Null);
    }
    let Some(record) = view.get_module_record::<ExtendedGoalRecord>("goal", id)? else {
        return Ok(Value::Null);
    };
    if record.id != id {
        return Ok(Value::Null);
    }
    current(binding, &record)
}

pub(crate) fn snapshot(view: &StoreSnapshot<'_>, owner: &str) -> Result<GoalSnapshot, StoreError> {
    let current = read_current(view, owner)?;
    let projection = project(&current, ledger(view, owner)?);
    Ok(GoalSnapshot {
        current,
        projection,
    })
}

pub(crate) fn current_conversation_goal(store: &Store, owner: &str) -> Result<Value, StoreError> {
    store.with_read_snapshot(|view| read_current(view, owner))
}

pub(crate) fn observation(
    store: &Store,
    owner: &str,
    goal_id: Option<&str>,
) -> Result<Value, StoreError> {
    store.with_read_snapshot(|view| {
        let session = crate::runtime_state::session_in_snapshot(view, owner)?;
        let canonical = session.as_ref().map_or(owner, |s| s.id.as_str());
        let GoalSnapshot { current, projection } = snapshot(view, canonical)?;
        if current.is_null() || goal_id.is_some_and(|id| id != current["id"]) { return Ok(Value::Null); }
        Ok(json!({
            "goal_id": current["id"], "conversation_id": owner, "control_token": projection["control_token"],
            "status": current["controlState"], "can_submit":projection["can_submit"],
            "can_pause":projection["can_pause"], "can_resume":projection["can_resume"],
            "can_cancel":projection["can_cancel"], "goal":current
        }))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Driver {
    Host { configured: bool },
    Device,
}

pub(crate) struct Commit {
    pub owner: String,
    pub operation_id: String,
    pub action: String,
    pub replay: bool,
    pub goal: GoalSnapshot,
}

impl Commit {
    pub fn response(&self, host: &str, wire_id: &str) -> Value {
        json!({
            "ok":true, "source_host_id":host, "conversationId":wire_id,
            "operationId":self.operation_id, "authoritative":true, "controlPending":false,
            "action":self.action, "goal":self.goal.current, "goalProjection":self.goal.projection
        })
    }

    pub fn should_launch(&self) -> bool {
        !self.replay && matches!(self.action.as_str(), "run" | "start" | "resume")
    }
}

type Error = (&'static str, String);
type ResultCode<T> = Result<T, Error>;
fn reject(code: &'static str) -> Error {
    (code, code.to_owned())
}

pub(crate) fn apply(
    store: &Store,
    suite: &ModulesSuite,
    wire_id: &str,
    body: &Value,
    driver: Driver,
) -> ResultCode<Commit> {
    if wire_id.trim().is_empty() || !body.is_object() {
        return Err(reject("invalid_goal_control"));
    }
    let nested = body.get("control").filter(|v| !v.is_null());
    let input = nested.unwrap_or(body);
    if !input.is_object()
        || input
            .str_non_empty(&["conversation_id", "conversationId"])
            .is_some_and(|id| !nola_types::same_session_id(id, wire_id))
        || (body
            .str_non_empty(&["conversation_id", "conversationId"])
            .is_some_and(|id| !nola_types::same_session_id(id, wire_id)))
    {
        return Err(reject("goal_ownership_mismatch"));
    }
    let explicit = input
        .str_non_empty(&["action", "operation", "kind"])
        .map(str::to_ascii_lowercase);
    let operation_id = input
        .str_non_empty(&["operationId", "operation_id"])
        .or_else(|| body.str_non_empty(&["operationId", "operation_id"]))
        .map(str::to_owned);
    if nested.is_some() && (operation_id.is_none() || explicit.is_none()) {
        return Err(reject("invalid_goal_control"));
    }
    let operation_id = operation_id.unwrap_or_else(new_id);
    if operation_id.len() > 256 || operation_id.chars().any(char::is_control) {
        return Err(reject("invalid_goal_control"));
    }
    let raw_digest = sha256_hex(input.to_string().as_bytes());
    let digest = sha256_hex(
        crate::daemon::canonical_json_value(input)
            .to_string()
            .as_bytes(),
    );
    let title = input.str_non_empty(&["title"]);
    let objective = input.str_non_empty(&["objective", "description", "goal"]);
    let expected_goal = input.str_non_empty(&["expectedGoalId", "expected_goal_id"]);
    let expected_token = input.str_non_empty(&["expectedControlToken", "expected_control_token"]);
    let wake = input.i64_any(&["wakeAtEpochMs", "wake_at_epoch_ms", "resume_at_ms"]);
    let list = |key: &str| -> ResultCode<Option<Vec<String>>> {
        let Some(raw) = input.get(key).filter(|v| !v.is_null()) else {
            return Ok(None);
        };
        let array = raw
            .as_array()
            .filter(|a| a.len() <= 256)
            .ok_or_else(|| reject("invalid_goal_control"))?;
        let items = array
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::trim)
                    .filter(|s| s.len() <= 8192)
                    .ok_or_else(|| reject("invalid_goal_control"))
            })
            .collect::<ResultCode<Vec<_>>>()?;
        Ok(Some(
            items
                .into_iter()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
                .collect(),
        ))
    };
    let constraints = list("constraints")?;
    let criteria = list("acceptance_criteria")?.or(list("acceptanceCriteria")?);
    store
        .with_write_tx(|tx| {
            let view = tx.snapshot();
            let session = crate::runtime_state::session_in_snapshot(&view, wire_id)?;
            let owner = session
                .as_ref()
                .map_or_else(|| wire_id.to_owned(), |s| s.id.clone());
            if tx.conversation_deleted(&owner)? {
                return Ok(Err(reject("conversation_deleted")));
            }
            if view.conversation_source_owner(&owner)?
                != nola_store::db::ConversationSourceOwner::Local
            {
                return Ok(Err(reject("goal_ownership_mismatch")));
            }
            let key = format!("conv_goal:{owner}");
            let binding = tx.get_kv(&key)?.unwrap_or(Value::Null);
            let bound = binding.str_non_empty(&["id"]);
            let mut operations = ledger(&view, &owner)?;
            let action = explicit.clone().unwrap_or_else(|| {
                if bound.is_none() {
                    "create"
                } else if title.is_none() && objective.is_none() {
                    "run"
                } else {
                    "update"
                }
                .to_owned()
            });
            if let Some(previous) = operations.get(&operation_id) {
                if previous["command_sha256"] != digest && previous["command_sha256"] != raw_digest
                {
                    return Ok(Err(reject("idempotency_conflict")));
                }
                let goal = snapshot(&view, &owner)?;
                return Ok(Ok(Commit {
                    owner,
                    operation_id,
                    action,
                    replay: true,
                    goal,
                }));
            }
            if let Some(expected) = body.val_any(&["expectedRevision", "expected_revision"]) {
                if expected.as_u64() != Some(revision(&binding, &operations)) {
                    return Ok(Err(reject("goal_revision_conflict")));
                }
            }
            let mut previous: Option<ExtendedGoalRecord> = match bound {
                Some(id) if view.goal_belongs_to(&owner, id, &binding)? => {
                    match tx.get_module_record::<ExtendedGoalRecord>("goal", id)? {
                        Some(record) if record.id == id => Some(record),
                        _ => return Ok(Err(reject("goal_ownership_mismatch"))),
                    }
                }
                Some(_) => return Ok(Err(reject("goal_ownership_mismatch"))),
                None => None,
            };
            let requested_id = input.str_non_empty(&["id", "goal_id", "goalId"]);
            if let (Some(actual), Some(requested)) = (bound, requested_id) {
                if actual != requested {
                    return Ok(Err(reject("goal_ownership_mismatch")));
                }
            }
            let terminal = previous
                .as_ref()
                .is_some_and(|v| matches!(v.status, GoalStatus::Completed | GoalStatus::Failed));
            if nested.is_none() && action == "create" && terminal && requested_id.is_none() {
                previous = None;
            } else if nested.is_some() && action == "start" {
                if objective.is_none() || expected_goal.is_some() || expected_token.is_some() {
                    return Ok(Err(reject("invalid_goal_control")));
                }
                if previous.is_some() && !terminal {
                    return Ok(Err(reject("goal_already_active")));
                }
                previous = None;
            } else if nested.is_some() || expected_goal.is_some() || expected_token.is_some() {
                if !matches!(action.as_str(), "pause" | "resume" | "cancel" | "schedule")
                    || expected_goal.is_none()
                    || bound != expected_goal
                    || expected_token.is_none()
                    || expected_token != binding.str_non_empty(&["control_token"])
                    || terminal
                {
                    return Ok(Err(reject("goal_revision_conflict")));
                }
                let paused = previous
                    .as_ref()
                    .is_some_and(|v| v.status == GoalStatus::Paused);
                if (action == "pause" && paused) || (action == "resume" && !paused) {
                    return Ok(Err(reject("goal_revision_conflict")));
                }
            }
            if nested.is_some()
                && matches!(action.as_str(), "start" | "resume")
                && matches!(driver, Driver::Host { configured: false })
            {
                return Ok(Err(reject("goal_host_default_unavailable")));
            }
            let creating = previous.is_none();
            if creating && !matches!(action.as_str(), "create" | "upsert" | "schedule" | "start") {
                return Ok(Err(reject("goal_not_found")));
            }
            let ts = now_ms();
            let mut record = if let Some(value) = previous {
                value
            } else {
                let id = if nested.is_some() {
                    format!("goal-{operation_id}")
                } else {
                    requested_id.map(str::to_owned).unwrap_or_else(new_id)
                };
                if id.len() > 512
                    || id.chars().any(char::is_control)
                    || tx.get_module_record::<Value>("goal", &id)?.is_some()
                {
                    return Ok(Err(reject("goal_ownership_mismatch")));
                }
                let Some(objective) = objective.or(title) else {
                    return Ok(Err(reject("invalid_goal_control")));
                };
                ExtendedGoalRecord {
                    id,
                    title: title
                        .map(str::to_owned)
                        .unwrap_or_else(|| objective.chars().take(80).collect()),
                    objective: objective.to_owned(),
                    workspace_root: session
                        .as_ref()
                        .filter(|_| driver == Driver::Device)
                        .map(|s| &s.workspace_root)
                        .filter(|p| !p.trim().is_empty())
                        .cloned()
                        .unwrap_or_else(|| suite.workspace_root.display().to_string()),
                    status: GoalStatus::Pending,
                    created_at_ms: ts,
                    updated_at_ms: ts,
                    progress_notes: Vec::new(),
                    lease_until_ms: None,
                    next_retry_at_ms: None,
                    needs_user_question: None,
                    retry_count: 0,
                    acceptance_criteria: Vec::new(),
                    accepted: false,
                }
            };

            let editing = creating || matches!(action.as_str(), "create" | "upsert" | "update");
            if editing {
                if let Some(title) = title {
                    record.title = title.to_owned();
                }
                if let Some(objective) = objective {
                    record.objective = objective.to_owned();
                }
                if let Some(criteria) = criteria {
                    record.acceptance_criteria = criteria;
                }
            }
            let constraints = if editing && (creating || constraints.is_some()) {
                json!(constraints.unwrap_or_default())
            } else {
                binding
                    .get("constraints")
                    .cloned()
                    .unwrap_or_else(|| json!([]))
            };
            let cancelled = matches!(action.as_str(), "cancel" | "stop");
            let now = ts.max(record.updated_at_ms.saturating_add(1));
            record.updated_at_ms = now;
            record.accepted = false;
            record.next_retry_at_ms = None;
            record.lease_until_ms = None;
            record.needs_user_question = None;
            match action.as_str() {
                "update" if record.status == GoalStatus::Paused => {}
                "create" | "upsert" | "update" | "run" | "start" | "resume" => {
                    record.status = GoalStatus::Pending;
                    record.retry_count = 0;
                }
                "schedule" | "schedule_resume" => {
                    let when = wake.or_else(|| nested.is_none().then(|| ts.saturating_add(60_000)));
                    let Some(when) = when.filter(|v| *v > ts && *v <= 9_007_199_254_740_991) else {
                        return Ok(Err(reject("invalid_goal_schedule")));
                    };
                    record.status = GoalStatus::Pending;
                    record.next_retry_at_ms = Some(when);
                }
                "pause" => record.status = GoalStatus::Paused,
                "cancel" | "stop" => record.status = GoalStatus::Failed,
                "complete" | "finish" => {
                    // Explicit user completion is distinct from verified acceptance.
                    record.status = GoalStatus::Completed;
                }
                _ => return Ok(Err(reject("unknown_goal_action"))),
            }
            let Some(rev) = revision(&binding, &operations).checked_add(1) else {
                return Ok(Err(reject("goal_revision_overflow")));
            };
            let execution = match driver {
                Driver::Device => "device",
                Driver::Host { .. } => "host",
            };
            if !creating
                && !terminal
                && binding
                    .str_non_empty(&["execution_driver"])
                    .is_some_and(|d| d != execution)
            {
                return Ok(Err(reject("goal_ownership_mismatch")));
            }
            // Only the association and user controls belong in kv. The worker
            // updates the goal record independently and is its sole authority.
            let association = json!({
                "id":record.id, "owns_record":creating || binding["owns_record"] == true,
                "conversationId":owner, "conversation_id":owner, "revision":rev,
                "control_generation":rev, "control_token":new_id(), "constraints":constraints,
                "cancelled":cancelled, "execution_driver":execution
            });
            operations[&operation_id] =
                json!({"command_sha256":digest, "goal_revision":rev, "rejection":null});
            tx.put_module_record("goal", &record.id, &record)?;
            tx.set_kv(&key, &association)?;
            let next = current(association, &record)?;
            tx.set_kv(&format!("conv_goal_ops:{owner}"), &operations)?;
            tx.append_event(
                &owner,
                "goal_updated",
                json!({
                    "action":action, "goal_id":record.id, "status":next["controlState"],
                    "title": record.title, "operation_id": operation_id
                }),
                50_000,
            )?;
            let projection = project(&next, operations);
            Ok(Ok(Commit {
                owner,
                operation_id,
                action,
                replay: false,
                goal: GoalSnapshot {
                    current: next,
                    projection,
                },
            }))
        })
        .map_err(|e| ("storage_error", e.to_string()))?
}

fn device_instruction(owner: &str, current: &Value) -> Value {
    if current["execution_driver"] != "device" {
        return json!({"type":"idle"});
    }
    let now = now_ms();
    let status = current.str_or(&["controlState"], "");
    let wake = match status {
        "scheduled" => current["next_wake_at_epoch_ms"].as_i64(),
        // A process may restart while the old lease is still valid. Recheck
        // when it expires, without attempting to steal an active worker.
        "running" => current["lease_until_ms"].as_i64(),
        "pending" => None,
        _ => return json!({"type":"idle"}),
    };
    if let Some(wake) = wake.filter(|at| *at > now) {
        return json!({"type":"wait", "wake_at_epoch_ms":wake});
    }
    json!({
        "type":"execute_goal", "goal_id":current["id"], "control_token":current["control_token"],
        "conversation_id":owner, "objective":current["objective"], "expected_updated_at_ms":current["updated_at_ms"]
    })
}

/// A foreground wake is read-only. It needs neither the operation ledger
/// nor the requirements, plan or progress history rendered in the inspector.
pub(crate) fn wake_instruction(
    store: &Store,
    wire_id: &str,
    expected_goal: Option<&str>,
) -> Result<Value, StoreError> {
    store.with_read_snapshot(|view| {
        let session = crate::runtime_state::session_in_snapshot(view, wire_id)?;
        let owner = session.as_ref().map_or(wire_id, |s| s.id.as_str());
        let current = read_current(view, owner)?;
        let instruction = if current["execution_driver"] == "device"
            && expected_goal.is_none_or(|id| current["id"] == id)
            && view.conversation_source_owner(owner)?
                == nola_store::db::ConversationSourceOwner::Local
        {
            device_instruction(owner, &current)
        } else {
            json!({"type":"idle"})
        };
        Ok(json!({"conversation_id":wire_id, "instruction":instruction}))
    })
}

/// Older v2 clients omit the precondition. Interactive deletion binds the
/// confirmation to both the selected goal and its last observed revision.
pub(crate) fn clear(store: &Store, owner: &str, request: &Value) -> ResultCode<()> {
    store
        .with_write_tx(|tx| {
            let key = format!("conv_goal:{owner}");
            let current = tx.get_kv(&key)?.unwrap_or_default();
            if let Some(id) = request.val_any(&["expectedGoalId", "expected_goal_id"]) {
                if !id.is_string() || current["id"] != *id {
                    return Ok(Err(reject("goal_revision_conflict")));
                }
            }
            if let Some(expected) = request.val_any(&["expectedRevision", "expected_revision"]) {
                if expected.as_u64().is_none() || expected != &current["revision"] {
                    return Ok(Err(reject("goal_revision_conflict")));
                }
            }
            if let Some(token) =
                request.val_any(&["expectedControlToken", "expected_control_token"])
            {
                if !token.is_string() || current["control_token"] != *token {
                    return Ok(Err(reject("goal_revision_conflict")));
                }
            }
            let view = tx.snapshot();
            if let Some(id) = current.str_non_empty(&["id"]) {
                if !view.goal_belongs_to(owner, id, &current)?
                    || current["execution_driver"] == "device"
                    || view.conversation_source_owner(owner)?
                        != nola_store::db::ConversationSourceOwner::Local
                {
                    return Ok(Err(reject("goal_ownership_mismatch")));
                }
            }
            tx.clear_conversation_goal(owner)?;
            Ok(Ok(()))
        })
        .map_err(|e| ("storage_error", e.to_string()))?
}

/// A device owns its model callback and tool policy. Never persist the route
/// or let a Host scheduler claim an embedded goal with a different model.
pub(crate) fn step_device(
    store: &Store,
    suite: &ModulesSuite,
    wire_id: &str,
    request: &Value,
) -> ResultCode<Value> {
    let control = request.get("control").filter(|v| !v.is_null());
    let mut interrupted = None;
    let (owner, goal, replay, operation) = if let Some(input) = control {
        if input
            .str_any(&["conversation_id"])
            .is_some_and(|id| !nola_types::same_session_id(id, wire_id))
        {
            return Err(reject("goal_ownership_mismatch"));
        }
        let input = input.get("control").unwrap_or(input);
        let commit = apply(
            store,
            suite,
            wire_id,
            &json!({"control":input}),
            Driver::Device,
        )?;
        if !commit.replay && matches!(commit.action.as_str(), "pause" | "cancel" | "schedule") {
            interrupted = cancel_bound_run(store, &commit.owner, input, None);
        }
        (
            commit.owner,
            commit.goal,
            commit.replay,
            Some(commit.operation_id),
        )
    } else {
        let owner = crate::runtime_state::resolve_canonical_session_id(store, wire_id);
        let goal = store
            .with_read_snapshot(|view| snapshot(view, &owner))
            .map_err(|e| ("storage_error", e.to_string()))?;
        (owner, goal, false, None)
    };
    let current = &goal.current;
    let status = current.str_or(&["controlState"], "");
    if control.is_none()
        && request["host_available"] == false
        && status == "running"
        && current["execution_driver"] == "device"
    {
        interrupted = cancel_bound_run(
            store,
            &owner,
            &json!({
                "expectedGoalId":current["id"], "expectedControlToken":current["control_token"]
            }),
            request.str_non_empty(&["expected_run_id"]),
        );
    }
    let instruction = if replay || request["host_available"] == false {
        json!({"type":"idle"})
    } else {
        device_instruction(&owner, current)
    };
    Ok(json!({
        "conversation_id":wire_id, "instruction":instruction, "operation_id":operation,
        "goal_projection":goal.projection, "replayed":replay, "interrupted_run_id":interrupted
    }))
}

/// A goal can finish and another conversation turn can start between the
/// transaction and this notification. Match both the lease and the live run.
fn cancel_bound_run(
    store: &Store,
    owner: &str,
    input: &Value,
    expected: Option<&str>,
) -> Option<String> {
    let id = input.str_non_empty(&["expectedGoalId", "expected_goal_id"])?;
    let token = input.str_non_empty(&["expectedControlToken", "expected_control_token"])?;
    let receipt = store.get_kv(&format!("goal_exec_owner:{id}")).ok()??;
    let run = receipt.str_non_empty(&["run_id"])?;
    if expected.is_some_and(|id| run != id) {
        return None;
    }
    let session = receipt
        .str_non_empty(&["runtime_conversation_id"])
        .unwrap_or(owner);
    if receipt["conversation_id"] != owner
        || receipt["goal_id"] != id
        || receipt["control_token"] != token
        || !nola_types::same_session_id(owner, session)
    {
        return None;
    }
    crate::shared_conversation_runtime()
        .request_cancel_run(session, run)
        .then(|| run.to_owned())
}

/// Bind a foreground model invocation only after acquiring the exact goal
/// selected by Core. Neither the prompt nor the model credential is persisted
/// in this execution receipt.
pub(crate) fn begin_device_execution(
    store: &Store,
    owner: &str,
    run: &str,
    assistant: &str,
    instruction: &Value,
    workspace: &std::path::Path,
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> Result<nola_modules::goal_worker::GoalExecution, String> {
    let canonical = crate::runtime_state::resolve_canonical_session_id(store, owner);
    let id = instruction
        .str_non_empty(&["goal_id"])
        .ok_or("invalid_goal_control")?;
    let token = instruction
        .str_non_empty(&["control_token"])
        .ok_or("invalid_goal_control")?;
    if instruction["type"] != "execute_goal"
        || run.is_empty()
        || assistant.is_empty()
        || instruction["conversation_id"] != canonical
    {
        return Err("goal_ownership_mismatch".into());
    }
    let execution = nola_modules::goal_worker::GoalExecution::acquire_device(
        store,
        &canonical,
        id,
        token,
        instruction["expected_updated_at_ms"]
            .as_i64()
            .ok_or("invalid_goal_control")?,
        workspace,
        cancel,
    )?;
    let host_id = crate::web_api::ensure_host_id(store);
    let receipt = json!({
        "execution_id":run, "run_id":run, "goal_id":id, "conversation_id":canonical,
        "contract_id":format!("goal-contract:{id}:{run}"), "assistant_message_id":assistant,
        "control_token": token, "host_id":host_id, "runtime_conversation_id":owner, "prepared_at_ms":now_ms()
    });
    store
        .with_write_tx(|tx| {
            let key = format!("goal_exec_owner_run:{canonical}:{id}:{run}");
            let binding = tx
                .get_kv(&format!("conv_goal:{canonical}"))?
                .unwrap_or_default();
            if binding["id"] != id
                || binding["control_token"] != token
                || tx.get_kv(&key)?.is_some()
            {
                return Err(StoreError::Other("goal_revision_conflict".into()));
            }
            tx.set_kv(&key, &receipt)?;
            tx.set_kv(&format!("goal_exec_owner:{id}"), &receipt)?;
            tx.set_kv(&format!("goal_exec_owner_conv:{canonical}"), &receipt)
        })
        .map_err(|e| e.to_string())?;
    Ok(execution)
}
