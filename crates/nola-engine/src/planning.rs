// SPDX-License-Identifier: AGPL-3.0-only
//! Session planning, structured todos, and interactive user input (`ToolTier::InteractiveOnly`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use nola_store::Store;
use nola_tools::{ToolContext, ToolHandler, ToolRegistry};
use nola_types::{
    now_ms, CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Callback invoked when `request_user_input` runs in an interactive Host (TUI/Web).
pub type UserInputCallback = Arc<dyn Fn(&str, &[String]) -> Option<String> + Send + Sync>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    pub status: String,
}

const DEFAULT_PLANNING_SESSION_KEY: &str = "__default__";

fn planning_session_key(session_id: &str) -> &str {
    let trimmed = session_id.trim();
    if trimmed.is_empty() {
        DEFAULT_PLANNING_SESSION_KEY
    } else {
        trimmed
    }
}

#[derive(Default)]
pub struct PlanningState {
    pub todos: Mutex<HashMap<String, Vec<TodoItem>>>,
    pub latest_plan: Mutex<HashMap<String, String>>,
    pub user_input: Mutex<HashMap<String, UserInputCallback>>,
}

fn lock_recover<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl PlanningState {
    pub fn set_user_input_callback(&self, cb: Option<UserInputCallback>) {
        self.set_user_input_callback_for_session(DEFAULT_PLANNING_SESSION_KEY, cb);
    }

    pub fn set_user_input_callback_for_session(
        &self,
        session_id: &str,
        cb: Option<UserInputCallback>,
    ) {
        let key = planning_session_key(session_id).to_string();
        let mut map = lock_recover(&self.user_input);
        match cb {
            Some(f) => {
                map.insert(key, f);
            }
            None => {
                map.remove(&key);
            }
        }
    }

    pub fn user_input_callback_for_session(&self, session_id: &str) -> Option<UserInputCallback> {
        let key = planning_session_key(session_id);
        let map = lock_recover(&self.user_input);
        map.get(key)
            .or_else(|| map.get(DEFAULT_PLANNING_SESSION_KEY))
            .cloned()
    }

    pub fn todos_for_session(&self, session_id: &str) -> Vec<TodoItem> {
        lock_recover(&self.todos)
            .get(planning_session_key(session_id))
            .cloned()
            .unwrap_or_default()
    }

    pub fn latest_plan_for_session(&self, session_id: &str) -> Option<String> {
        lock_recover(&self.latest_plan)
            .get(planning_session_key(session_id))
            .cloned()
    }

    pub fn clear_session(&self, session_id: &str) {
        let key = planning_session_key(session_id);
        lock_recover(&self.todos).remove(key);
        lock_recover(&self.latest_plan).remove(key);
        lock_recover(&self.user_input).remove(key);
    }
}

pub fn register_planning_tools(
    store: Store,
    state: &Arc<PlanningState>,
    registry: &mut ToolRegistry,
) {
    registry.register(Arc::new(UpdateTodosTool {
        store: store.clone(),
        state: Arc::clone(state),
    }));
    registry.register(Arc::new(ProposePlanTool {
        store,
        state: Arc::clone(state),
    }));
    registry.register(Arc::new(RequestUserInputTool {
        state: Arc::clone(state),
    }));
}

/// The editable plan has its own CAS revision. Progress can change independently
/// through update_agent_todos without incrementing that revision.
pub struct SessionChecklist {
    pub raw: Value,
    revision: u64,
    updated_at_ms: i64,
}

impl SessionChecklist {
    pub fn progress(&self, conversation_id: &str) -> Value {
        let todos: Vec<_> = session_todo_items(&self.raw)
            .into_iter()
            .map(|todo| json!({"id":todo.id, "content":todo.title, "status":todo.status}))
            .collect();
        json!({
            "conversation_id": conversation_id, "todos": todos,
            "revision": self.revision, "updated_at_ms": self.updated_at_ms
        })
    }
}

/// Read both v2 forms from one WAL snapshot. An explicitly empty list clears
/// older rows. A markdown proposal has no checklist and cannot replace one.
pub fn session_todos_snapshot(
    view: &nola_store::db::StoreSnapshot<'_>,
    session_id: &str,
) -> Result<SessionChecklist, nola_store::StoreError> {
    let live = view.get_kv_with_timestamp(&format!("todos:{session_id}"))?
        .filter(|(value, _)| value.get("todos").unwrap_or(value).is_array());
    let (mut plan, saved_at) = view.get_kv_with_timestamp(&format!("plan:{session_id}"))?
        .unwrap_or((Value::Null, 0));
    let revision = plan["revision"].as_u64().unwrap_or(0);
    let (raw, updated_at_ms) = match live {
        Some((value, at)) if at >= saved_at || !plan["todos"].is_array() => (value, at),
        _ if plan["todos"].is_array() => {
            let todos = plan["todos"].take();
            (json!({"session_id": session_id, "todos": todos, "updated_at_ms": saved_at}), saved_at)
        }
        _ => (json!({"session_id": session_id, "todos": []}), saved_at),
    };
    Ok(SessionChecklist { raw, revision, updated_at_ms })
}

pub fn load_session_todos(store: &Store, session_id: &str) -> Value {
    store.with_read_snapshot(|view| session_todos_snapshot(view, session_id))
        .map(|checklist| checklist.raw)
        .unwrap_or_else(|_| json!({"session_id": session_id, "todos": []}))
}

/// v2 exposes the persisted object on the wire. Consumers that need a
/// checklist should also recognize the array returned by v2 list commands.
pub fn session_todo_items(raw: &Value) -> Vec<TodoItem> {
    let Some(rows) = raw.get("todos").unwrap_or(raw).as_array() else { return Vec::new(); };
    let mut items = decode_todo_items(rows);
    // Models occasionally reuse an id. Keep the first and preserve every
    // other row under a deterministic key without rewriting stored data.
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    for (index, item) in items.iter_mut().enumerate() {
        if seen.insert(item.id.clone()) { continue; }
        let original = item.id.clone();
        let mut suffix = index + 1;
        loop {
            item.id = format!("{original}-{suffix}");
            if seen.insert(item.id.clone()) { break; }
            suffix += 1;
        }
    }
    items
}

fn decode_todo_items(arr: &[Value]) -> Vec<TodoItem> {
    arr
        .iter()
        .enumerate()
        .map(|(i, v)| {
            if let Some(s) = v.as_str() {
                return TodoItem {
                    id: format!("t{}", i + 1),
                    title: s.trim().to_string(),
                    status: "pending".to_string(),
                };
            }
            let id = match v.get("id") {
                Some(Value::String(s)) if !s.trim().is_empty() => s.trim().to_string(),
                Some(Value::Number(n)) => n.to_string(),
                _ => format!("t{}", i + 1),
            };
            let title = first_non_empty_str(
                v,
                &["title", "content", "text", "task", "description", "label"],
            )
            .unwrap_or("")
            .to_string();
            let status = v
                .get("status")
                .and_then(|s| s.as_str())
                .map(normalize_todo_status)
                .unwrap_or_else(|| "pending".to_string());
            TodoItem { id, title, status }
        })
        .collect()
}

/// Load the persisted proposed plan for a specific session.
pub fn load_session_plan(store: &Store, session_id: &str) -> Value {
    let key = format!("plan:{session_id}");
    store
        .get_kv(&key)
        .ok()
        .flatten()
        .unwrap_or(Value::Null)
}

/// Commands that change the persisted plan, its mode, or both. A save with
/// expected revision zero is create-only. Upserts can omit the precondition.
pub enum PlanChange<'a> {
    Mode(bool),
    Todos(Value),
    Propose {
        title: &'a str,
        content: &'a str,
    },
    Save {
        todos: Value,
        sop: Value,
        updated_at_ms: i64,
        expected: Option<u64>,
        mode: Option<bool>,
    },
    Approve,
    Reject(Option<&'a str>),
    Clear,
}

pub fn commit_session_plan(
    store: &Store,
    id: &str,
    change: PlanChange<'_>,
) -> Result<Value, (&'static str, String)> {
    store
        .with_write_tx(|tx| {
            if tx.conversation_deleted(id)? {
                return Ok(Err((
                    "conversation_not_found",
                    "Conversation no longer exists".into(),
                )));
            }
            let key = format!("plan:{id}");
            let mut plan = tx.get_kv(&key)?.unwrap_or(Value::Null);
            let previous = plan["revision"].as_u64();
            let current = previous.unwrap_or(0);
            let next = || {
                current
                    .checked_add(1)
                    .ok_or_else(|| nola_store::StoreError::Other("plan revision overflow".into()))
            };
            let mode = match change {
                PlanChange::Todos(value) => {
                    tx.set_kv(&format!("todos:{id}"), &value)?;
                    return Ok(Ok(value));
                }
                PlanChange::Mode(enabled) => {
                    tx.append_event(id, "plan_mode_updated", json!({"enabled":enabled}), 50_000)?;
                    tx.set_kv(&format!("plan_mode:{id}"), &json!(enabled))?;
                    return Ok(Ok(Value::Null));
                }
                PlanChange::Propose { title, content } => {
                    plan = json!({
                        "session_id": id, "revision": next()?, "previous_revision": previous,
                        "title": title, "content": content, "markdown": content,
                        "status": "proposed", "updated_at_ms": now_ms()
                    });
                    None
                }
                PlanChange::Save {
                    todos,
                    sop,
                    updated_at_ms,
                    expected,
                    mode,
                } => {
                    if let Some(expected) = expected.filter(|value| *value != current) {
                        return Ok(Err((
                            "revision_conflict",
                            json!({
                                "scope_id": format!("conversation_plan:{id}"),
                                "expected_revision": expected, "actual_revision": current
                            })
                            .to_string(),
                        )));
                    }
                    plan = json!({
                        "conversation_id": id, "session_id": id, "todos": todos, "plan": todos,
                        "sop": sop, "revision": next()?, "updated_at_ms": updated_at_ms
                    });
                    mode
                }
                PlanChange::Approve => {
                    if !plan.is_object() {
                        return Ok(Err((
                            "plan_approval_failed",
                            format!("no proposed plan found for session '{id}'"),
                        )));
                    }
                    let ts = now_ms();
                    plan["status"] = json!("approved");
                    plan["approved_at_ms"] = json!(ts);
                    plan["updated_at_ms"] = json!(ts);
                    let existing_has_todos = tx
                        .get_kv(&format!("todos:{id}"))?
                        .as_ref()
                        .and_then(|v| v.get("todos").unwrap_or(v).as_array())
                        .is_some_and(|arr| !arr.is_empty());
                    if !existing_has_todos {
                        let md = plan["markdown"]
                            .as_str()
                            .or_else(|| plan["content"].as_str())
                            .unwrap_or_default();
                        let seeded = extract_plan_steps_from_markdown(md);
                        if !seeded.is_empty() {
                            plan["steps"] = json!(seeded);
                            if let Some(obj) = plan.as_object_mut() {
                                obj.remove("todos");
                            }
                            tx.set_kv(
                                &format!("todos:{id}"),
                                &json!({
                                    "session_id": id,
                                    "updated_at_ms": ts.saturating_add(1),
                                    "todos": seeded,
                                }),
                            )?;
                        }
                    }
                    tx.append_event(id, "plan_approved", json!({"plan":plan}), 50_000)?;
                    Some(false)
                }
                PlanChange::Reject(feedback) => {
                    if !plan.is_object() {
                        plan = json!({});
                    }
                    plan["status"] = json!("rejected");
                    plan["updatedAt"] = json!(chrono::Utc::now().to_rfc3339());
                    if let Some(text) = feedback {
                        plan["feedback"] = json!(text);
                    }
                    tx.append_event(
                        id,
                        "plan_rejected",
                        json!({"plan":plan,"feedback":feedback}),
                        50_000,
                    )?;
                    Some(false)
                }
                PlanChange::Clear => {
                    plan = Value::Null;
                    tx.append_event(id, "plan_cleared", json!({}), 50_000)?;
                    Some(false)
                }
            };
            tx.set_kv(&key, &plan)?;
            if let Some(enabled) = mode {
                tx.set_kv(&format!("plan_mode:{id}"), &json!(enabled))?;
            }
            Ok(Ok(plan))
        })
        .map_err(|error| ("storage_error", error.to_string()))?
}

/// Enable or disable Plan Mode for a specific session (`kv["plan_mode:{session_id}"]`).
pub fn set_plan_mode(store: &Store, session_id: &str, enabled: bool) -> Result<(), nola_store::StoreError> {
    commit_session_plan(store, session_id, PlanChange::Mode(enabled))
        .map(|_| ())
        .map_err(|(_, message)| nola_store::StoreError::Other(message))
}

/// Returns true when Plan Mode is currently active for `session_id`.
pub fn is_plan_mode(store: &Store, session_id: &str) -> bool {
    let key = format!("plan_mode:{session_id}");
    decode_plan_mode(store.get_kv(&key).ok().flatten())
}

pub fn decode_plan_mode(value: Option<Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => b,
        Some(Value::String(s)) => matches!(
            s.trim().to_ascii_lowercase().as_str(),
            "true" | "1" | "yes" | "on"
        ),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    }
}

/// Approve the latest proposed plan for `session_id` and automatically exit Plan Mode.
pub fn approve_agent_plan(store: &Store, session_id: &str) -> Result<Value, String> {
    commit_session_plan(store, session_id, PlanChange::Approve).map_err(|(_, message)| message)
}

fn normalize_todo_status(raw: &str) -> String {
    let norm = raw.trim().to_ascii_lowercase();
    match norm.as_str() {
        "" | "pending" | "todo" | "open" | "not_started" => "pending".to_string(),
        "in_progress" | "in-progress" | "in progress" | "active" | "running" | "working" => {
            "in_progress".to_string()
        }
        "done" | "completed" | "complete" | "finished" => "done".to_string(),
        "blocked" | "stuck" | "waiting" => "blocked".to_string(),
        _ => norm,
    }
}

fn first_non_empty_str<'a>(val: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| {
        val.get(*k)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
    })
}

fn item_text(item: &Value, keys: &[&str]) -> Option<String> {
    match item {
        Value::String(s) => {
            let trimmed = s.trim();
            (!trimmed.is_empty()).then(|| trimmed.to_string())
        }
        Value::Object(_) => first_non_empty_str(item, keys).map(ToString::to_string),
        _ => None,
    }
}

fn extract_option_strings(val: &Value) -> Vec<String> {
    val.get("options")
        .or_else(|| val.get("choices"))
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|item| item_text(item, &["label", "title", "text", "name", "value"]))
                .collect()
        })
        .unwrap_or_default()
}

struct UpdateTodosTool {
    store: Store,
    state: Arc<PlanningState>,
}

impl ToolHandler for UpdateTodosTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "update_agent_todos".into(),
                description: "Maintain a structured live todo checklist for complex multi-step work.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "todos": {
                            "type": "array",
                            "items": {
                                "type": "object",
                                "properties": {
                                    "id": { "type": "string" },
                                    "title": { "type": "string" },
                                    "status": { "type": "string", "enum": ["pending", "in_progress", "done", "blocked"] }
                                },
                                "required": ["title", "status"]
                            }
                        }
                    },
                    "required": ["todos"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(arr) = args
            .get("todos")
            .or_else(|| args.get("items"))
            .or_else(|| args.get("tasks"))
            .and_then(|v| v.as_array())
        else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'todos' array", None);
        };
        let items = decode_todo_items(arr);
        let val = match commit_session_plan(
            &self.store,
            &ctx.session_id,
            PlanChange::Todos(json!({ "session_id": ctx.session_id, "updated_at_ms": now_ms(), "todos": items })),
        ) {
            Ok(value) => value,
            Err((code, message)) => return ToolExecutionResult::err_structured(code, message, None),
        };
        self.state
            .todos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                planning_session_key(&ctx.session_id).to_string(),
                items.clone(),
            );

        ToolExecutionResult::ok_structured(val, format!("Updated {} todo item(s)", items.len()))
    }
}

struct ProposePlanTool {
    store: Store,
    state: Arc<PlanningState>,
}

impl ToolHandler for ProposePlanTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "propose_agent_plan".into(),
                description: "Record and present a structured implementation plan before executing risky or broad changes.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "title": { "type": "string" },
                        "content": { "type": "string", "description": "Plan body in Markdown" },
                        "markdown": { "type": "string", "description": "Alias for content" }
                    },
                    "required": ["title"]
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::System,
            read_only: true,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let title = args
            .get("title")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Plan");
        let body = first_non_empty_str(
            &args,
            &["content", "markdown", "plan", "body", "description", "summary"],
        );
        let rendered_steps = args
            .get("steps")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| {
                        item_text(item, &["title", "content", "text", "step", "description", "name"])
                    })
                    .enumerate()
                    .map(|(idx, step)| format!("{}. {step}", idx + 1))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .filter(|s| !s.is_empty());
        let content = match (body, rendered_steps) {
            (Some(b), Some(steps)) => format!("{b}\n\n{steps}"),
            (Some(b), None) => b.to_string(),
            (None, Some(steps)) => steps,
            (None, None) => String::new(),
        };
        let val = match commit_session_plan(
            &self.store,
            &ctx.session_id,
            PlanChange::Propose { title, content: &content },
        ) {
            Ok(value) => value,
            Err((code, message)) => return ToolExecutionResult::err_structured(code, message, None),
        };
        let revision = val["revision"].as_u64().unwrap_or_default();
        self.state
            .latest_plan
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                planning_session_key(&ctx.session_id).to_string(),
                content.clone(),
            );

        ToolExecutionResult::ok_structured(
            val,
            format!("Proposed plan rev {revision}: {title}"),
        )
    }
}

struct RequestUserInputTool {
    state: Arc<PlanningState>,
}

impl ToolHandler for RequestUserInputTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "request_user_input".into(),
                description: "Ask the user a clarifying question in an interactive session (hidden automatically in headless/batch runs).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "question": { "type": "string" },
                        "options": { "type": "array", "items": { "type": "string" } },
                        "multi_select": { "type": "boolean" }
                    },
                    "required": ["question"]
                }),
            },
            tier: ToolTier::InteractiveOnly,
            domain: CapabilityDomain::InteractiveUi,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let mut options = extract_option_strings(&args);
        let multi_select = args
            .get("multi_select")
            .or_else(|| args.get("is_multi_select"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut question = if let Some(q) =
            first_non_empty_str(&args, &["question", "prompt", "message", "title", "text"])
        {
            q.to_string()
        } else if let Some(arr) = args.get("questions").and_then(|v| v.as_array()) {
            let extracted: Vec<(String, Vec<String>)> = arr
                .iter()
                .filter_map(|item| match item {
                    Value::String(s) => {
                        let t = s.trim();
                        (!t.is_empty()).then(|| (t.to_string(), Vec::new()))
                    }
                    Value::Object(_) => first_non_empty_str(
                        item,
                        &["question", "prompt", "message", "title", "text"],
                    )
                    .map(|q| (q.to_string(), extract_option_strings(item))),
                    _ => None,
                })
                .collect();
            if extracted.is_empty() {
                return ToolExecutionResult::err_structured("missing_param", "missing 'question'", None);
            } else if extracted.len() == 1 {
                if options.is_empty() {
                    options = extracted[0].1.clone();
                }
                extracted[0].0.clone()
            } else {
                let non_empty_opt_sets: Vec<&Vec<String>> =
                    extracted.iter().map(|(_, opts)| opts).filter(|opts| !opts.is_empty()).collect();
                if options.is_empty() && non_empty_opt_sets.len() == 1 {
                    options = non_empty_opt_sets[0].clone();
                }
                extracted
                    .into_iter()
                    .enumerate()
                    .map(|(idx, (q, sub_opts))| {
                        if sub_opts.is_empty() || !options.is_empty() {
                            format!("{}. {q}", idx + 1)
                        } else {
                            format!("{}. {q} ({})", idx + 1, sub_opts.join(" / "))
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        } else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'question'", None);
        };
        if multi_select && !options.is_empty() && !question.contains("[multi-select]") {
            question.push_str(" (select one or more)");
        }
        let cb = self.state.user_input_callback_for_session(&ctx.session_id);
        match cb.and_then(|f| f(&question, &options)) {
            Some(answer) => ToolExecutionResult::ok_structured(
                json!({"question": question, "answer": answer}),
                "Received user input",
            ),
            None if ctx.cancel.as_deref().is_some_and(|flag| flag.load(std::sync::atomic::Ordering::Acquire)) =>
                ToolExecutionResult::err_structured("cancelled", "Question cancelled", None),
            None => ToolExecutionResult::err_structured(
                "interactive_unavailable",
                "no interactive user input channel is attached; proceed autonomously with best judgment",
                None,
            ),
        }
    }
}

/// Extract ordered checklist items from a Markdown plan proposal (`1. ...`, `- ...`, `- [ ] ...`)
/// so approving a plan automatically populates the session's live todo checklist when empty.
fn extract_plan_steps_from_markdown(markdown: &str) -> Vec<Value> {
    let mut steps = Vec::new();
    let mut in_fence = false;
    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() {
            continue;
        }
        let candidate = if let Some(rest) = trimmed
            .strip_prefix("- [ ] ")
            .or_else(|| trimmed.strip_prefix("- [x] "))
            .or_else(|| trimmed.strip_prefix("- [X] "))
            .or_else(|| trimmed.strip_prefix("* [ ] "))
            .or_else(|| trimmed.strip_prefix("- "))
            .or_else(|| trimmed.strip_prefix("* "))
        {
            Some(rest.trim())
        } else {
            let digits = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
            if digits > 0 && digits <= 3 {
                let after = &trimmed[digits..];
                after
                    .strip_prefix(". ")
                    .or_else(|| after.strip_prefix(") "))
                    .map(str::trim)
            } else {
                None
            }
        };
        if let Some(title) = candidate.filter(|t| t.len() >= 3) {
            let idx = steps.len() + 1;
            let clean = title.chars().take(160).collect::<String>();
            steps.push(json!({
                "id": format!("plan-step-{idx}"),
                "title": clean,
                "content": clean,
                "status": "pending",
            }));
            if steps.len() >= 20 {
                break;
            }
        }
    }
    steps
}
