// SPDX-License-Identifier: Apache-2.0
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
        let mut map = self.user_input.lock().unwrap_or_else(|e| e.into_inner());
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
        let map = self.user_input.lock().unwrap_or_else(|e| e.into_inner());
        map.get(key)
            .or_else(|| map.get(DEFAULT_PLANNING_SESSION_KEY))
            .cloned()
    }

    pub fn todos_for_session(&self, session_id: &str) -> Vec<TodoItem> {
        let key = planning_session_key(session_id);
        self.todos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
            .unwrap_or_default()
    }

    pub fn latest_plan_for_session(&self, session_id: &str) -> Option<String> {
        let key = planning_session_key(session_id);
        self.latest_plan
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(key)
            .cloned()
    }

    pub fn clear_session(&self, session_id: &str) {
        let key = planning_session_key(session_id);
        self.todos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        self.latest_plan
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
        self.user_input
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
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

/// Load the persisted structured todos for a specific session.
pub fn load_session_todos(store: &Store, session_id: &str) -> Value {
    let key = format!("todos:{session_id}");
    store
        .get_kv(&key)
        .ok()
        .flatten()
        .unwrap_or_else(|| json!({"session_id": session_id, "todos": []}))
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

/// Enable or disable Plan Mode for a specific session (`kv["plan_mode:{session_id}"]`).
pub fn set_plan_mode(store: &Store, session_id: &str, enabled: bool) -> Result<(), nola_store::StoreError> {
    let key = format!("plan_mode:{session_id}");
    store.set_kv(&key, &Value::Bool(enabled))
}

/// Returns true when Plan Mode is currently active for `session_id`.
pub fn is_plan_mode(store: &Store, session_id: &str) -> bool {
    let key = format!("plan_mode:{session_id}");
    match store.get_kv(&key).ok().flatten() {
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
    let key = format!("plan:{session_id}");
    let mut plan = store
        .get_kv(&key)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| format!("no proposed plan found for session '{session_id}'"))?;
    let obj = plan
        .as_object_mut()
        .ok_or_else(|| format!("invalid plan payload for session '{session_id}'"))?;
    let ts = now_ms();
    obj.insert("status".into(), Value::String("approved".into()));
    obj.insert("approved_at_ms".into(), json!(ts));
    obj.insert("updated_at_ms".into(), json!(ts));
    store.set_kv(&key, &plan).map_err(|e| e.to_string())?;
    set_plan_mode(store, session_id, false).map_err(|e| e.to_string())?;
    Ok(plan)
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

fn extract_option_strings(val: &Value) -> Vec<String> {
    let Some(arr) = val
        .get("options")
        .or_else(|| val.get("choices"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|item| match item {
            Value::String(s) => {
                let trimmed = s.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_string())
            }
            Value::Object(_) => {
                first_non_empty_str(item, &["label", "title", "text", "name", "value"])
                    .map(ToString::to_string)
            }
            _ => None,
        })
        .collect()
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
        let items: Vec<TodoItem> = arr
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
            .collect();
        self.state
            .todos
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                planning_session_key(&ctx.session_id).to_string(),
                items.clone(),
            );
        let val = json!({
            "session_id": ctx.session_id,
            "updated_at_ms": now_ms(),
            "todos": items,
        });
        let key = format!("todos:{}", ctx.session_id);
        let _ = self.store.set_kv(&key, &val);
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
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|item| match item {
                        Value::String(s) => {
                            let t = s.trim();
                            (!t.is_empty()).then(|| t.to_string())
                        }
                        Value::Object(_) => first_non_empty_str(
                            item,
                            &["title", "content", "text", "step", "description", "name"],
                        )
                        .map(ToString::to_string),
                        _ => None,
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
        self.state
            .latest_plan
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                planning_session_key(&ctx.session_id).to_string(),
                content.clone(),
            );
        let key = format!("plan:{}", ctx.session_id);
        let prev_rev = self
            .store
            .get_kv(&key)
            .ok()
            .flatten()
            .and_then(|v| v.get("revision").and_then(|r| r.as_u64()));
        let revision = prev_rev.unwrap_or(0) + 1;
        let val = json!({
            "session_id": ctx.session_id,
            "revision": revision,
            "previous_revision": prev_rev,
            "title": title,
            "content": content,
            "markdown": content,
            "status": "proposed",
            "updated_at_ms": now_ms(),
        });
        let _ = self.store.set_kv(&key, &val);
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
                        "options": { "type": "array", "items": { "type": "string" } }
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
        let question = if let Some(q) =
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
                extracted
                    .into_iter()
                    .map(|(q, _)| q)
                    .collect::<Vec<_>>()
                    .join("\n")
            }
        } else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'question'", None);
        };
        let cb = self.state.user_input_callback_for_session(&ctx.session_id);
        match cb.and_then(|f| f(&question, &options)) {
            Some(answer) => ToolExecutionResult::ok_structured(
                json!({"question": question, "answer": answer}),
                "Received user input",
            ),
            None => ToolExecutionResult::err_structured(
                "interactive_unavailable",
                "no interactive user input channel is attached; proceed autonomously with best judgment",
                None,
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planning_tools_forgive_weak_model_parameter_variants() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let state = Arc::new(PlanningState::default());
        let mut reg = ToolRegistry::default();
        register_planning_tools(store, &state, &mut reg);
        let ctx = ToolContext::new(dir.path()).with_session_id("sess-plan-weak");

        // update_agent_todos: items alias, string item, numeric id, content/task alias, status normalization
        let todos_res = reg.execute(
            "update_agent_todos",
            &ctx,
            json!({
                "items": [
                    "Plain string task",
                    {"id": 2, "content": "Run unit tests", "status": "In-Progress"},
                    {"task": "Ship release", "status": "completed"},
                    {"label": "Await review", "status": "stuck"},
                    {"description": "Backlog item", "status": "not_started"}
                ]
            }),
        );
        assert!(!todos_res.is_error);
        let todos = todos_res.payload.to_model_value()["todos"].clone();
        assert_eq!(todos[0]["id"], "t1");
        assert_eq!(todos[0]["title"], "Plain string task");
        assert_eq!(todos[0]["status"], "pending");
        assert_eq!(todos[1]["id"], "2");
        assert_eq!(todos[1]["title"], "Run unit tests");
        assert_eq!(todos[1]["status"], "in_progress");
        assert_eq!(todos[2]["status"], "done");
        assert_eq!(todos[3]["status"], "blocked");
        assert_eq!(todos[4]["status"], "pending");

        // propose_agent_plan: blank title fallback + summary + steps rendering
        let plan_res = reg.execute(
            "propose_agent_plan",
            &ctx,
            json!({
                "title": "   ",
                "summary": "Refactor auth flow",
                "steps": ["Audit handlers", {"title": "Add regression tests"}]
            }),
        );
        assert!(!plan_res.is_error);
        let pv = plan_res.payload.to_model_value();
        assert_eq!(pv["title"], "Plan");
        assert_eq!(
            pv["content"],
            "Refactor auth flow\n\n1. Audit handlers\n2. Add regression tests"
        );

        // request_user_input: prompt alias + choices with objects
        let captured = Arc::new(Mutex::new(Vec::<(String, Vec<String>)>::new()));
        let cap_cb = Arc::clone(&captured);
        state.set_user_input_callback(Some(Arc::new(move |q, opts| {
            cap_cb
                .lock()
                .unwrap()
                .push((q.to_string(), opts.to_vec()));
            Some("ok".to_string())
        })));

        let r1 = reg.execute(
            "request_user_input",
            &ctx,
            json!({
                "prompt": "Pick environment",
                "choices": ["staging", {"label": "production"}, {"value": "dev"}]
            }),
        );
        assert!(!r1.is_error);

        // request_user_input: single-item questions array with embedded options
        let r2 = reg.execute(
            "request_user_input",
            &ctx,
            json!({
                "questions": [
                    {"text": "Deploy now?", "options": [{"title": "Yes"}, "No"]}
                ]
            }),
        );
        assert!(!r2.is_error);

        // request_user_input: multi-item questions array joined
        let r3 = reg.execute(
            "request_user_input",
            &ctx,
            json!({
                "questions": ["First question?", {"prompt": "Second question?"}]
            }),
        );
        assert!(!r3.is_error);

        let log = captured.lock().unwrap();
        assert_eq!(log[0].0, "Pick environment");
        assert_eq!(log[0].1, vec!["staging", "production", "dev"]);
        assert_eq!(log[1].0, "Deploy now?");
        assert_eq!(log[1].1, vec!["Yes", "No"]);
        assert_eq!(log[2].0, "First question?\nSecond question?");
    }

    #[test]
    fn planning_state_isolates_sessions_and_recovers_from_poisoned_locks() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open_in_memory().unwrap();
        let state = Arc::new(PlanningState::default());
        let mut reg = ToolRegistry::default();
        register_planning_tools(store, &state, &mut reg);

        let ctx_a = ToolContext::new(dir.path()).with_session_id("sess-A");
        let ctx_b = ToolContext::new(dir.path()).with_session_id("sess-B");

        state.set_user_input_callback_for_session(
            "sess-A",
            Some(Arc::new(|_q, _opts| Some("answer-A".into()))),
        );
        state.set_user_input_callback_for_session(
            "sess-B",
            Some(Arc::new(|_q, _opts| Some("answer-B".into()))),
        );

        let _ = reg.execute(
            "update_agent_todos",
            &ctx_a,
            json!({"todos": [{"title": "Task A", "status": "pending"}]}),
        );
        let _ = reg.execute(
            "update_agent_todos",
            &ctx_b,
            json!({"todos": [{"title": "Task B", "status": "done"}]}),
        );
        let _ = reg.execute(
            "propose_agent_plan",
            &ctx_a,
            json!({"title": "Plan A", "content": "Body A"}),
        );
        let _ = reg.execute(
            "propose_agent_plan",
            &ctx_b,
            json!({"title": "Plan B", "content": "Body B"}),
        );

        assert_eq!(state.todos_for_session("sess-A").len(), 1);
        assert_eq!(state.todos_for_session("sess-A")[0].title, "Task A");
        assert_eq!(state.todos_for_session("sess-B")[0].title, "Task B");
        assert_eq!(state.latest_plan_for_session("sess-A").as_deref(), Some("Body A"));
        assert_eq!(state.latest_plan_for_session("sess-B").as_deref(), Some("Body B"));

        let res_a = reg.execute("request_user_input", &ctx_a, json!({"question": "Q?"}));
        let res_b = reg.execute("request_user_input", &ctx_b, json!({"question": "Q?"}));
        assert_eq!(res_a.payload.to_model_value()["answer"], "answer-A");
        assert_eq!(res_b.payload.to_model_value()["answer"], "answer-B");

        // Poison all three mutexes and verify PlanningState recovers without panicking
        let st_poison = Arc::clone(&state);
        let _ = std::thread::spawn(move || {
            let _g1 = st_poison.todos.lock().unwrap();
            let _g2 = st_poison.latest_plan.lock().unwrap();
            let _g3 = st_poison.user_input.lock().unwrap();
            panic!("intentional poison");
        })
        .join();

        assert!(state.todos.is_poisoned());
        assert!(state.latest_plan.is_poisoned());
        assert!(state.user_input.is_poisoned());

        assert_eq!(state.todos_for_session("sess-A")[0].title, "Task A");
        assert_eq!(state.latest_plan_for_session("sess-B").as_deref(), Some("Body B"));
        let res_after = reg.execute("request_user_input", &ctx_a, json!({"question": "Still works?"}));
        assert!(!res_after.is_error);
        assert_eq!(res_after.payload.to_model_value()["answer"], "answer-A");
    }
}
