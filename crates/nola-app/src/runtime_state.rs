// SPDX-License-Identifier: Apache-2.0
//! Authoritative Rust persistence & hydration bridge for `ConversationControlState`
//! (per-conversation drafts, permission profile, plan mode, projection cursor, and model overrides).
//!
//! All platforms (Web, macOS, iOS, Android, CLI/TUI) read and patch conversation control state
//! through this module so no client needs to maintain divergent local draft/mode state machines.

use nola_engine::{
    is_plan_mode, set_plan_mode, BackgroundTaskSummary, ConversationControlState,
    ConversationRuntime, ConversationSnapshot,
};
use nola_store::Store;
use nola_types::{now_ms, PermissionProfile};
use serde_json::{json, Value};

use crate::web_api::{normalize_permission_profile, session_meta_key};

pub fn session_draft_key(conversation_id: &str) -> String {
    format!("session_draft:{conversation_id}")
}

/// Canonical reasoning-effort normalizer shared across Web, Daemon, CLI, and TUI.
/// `"automatic"` or empty strings clear the override (`None`); recognized levels normalize to lowercase.
pub fn normalize_reasoning_effort(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "" | "automatic" | "auto" | "default" => None,
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" => Some(trimmed),
        _ => None,
    }
}

fn conversation_projection_sequence(store: &Store, conversation_id: &str) -> u64 {
    let raw = store
        .latest_event_sequence(conversation_id)
        .unwrap_or(0)
        .max(0) as u64;
    let proj_scope = Store::conversation_projection_scope(conversation_id);
    let proj = store.latest_event_sequence(&proj_scope).unwrap_or(0).max(0) as u64;
    raw.max(proj)
}

/// Hydrate durable control plane state for `conversation_id` from SQLite KV + event log.
pub fn load_conversation_control_state(
    store: &Store,
    conversation_id: &str,
) -> ConversationControlState {
    let draft_kv = store
        .get_kv(&session_draft_key(conversation_id))
        .ok()
        .flatten()
        .unwrap_or(Value::Null);
    let meta_kv = store
        .get_kv(&session_meta_key(conversation_id))
        .ok()
        .flatten()
        .unwrap_or(Value::Null);

    let draft_text = draft_kv
        .get("draft_text")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    let draft_attachments = draft_kv
        .get("draft_attachments")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let model_override = draft_kv
        .get("model_override")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            meta_kv
                .get("selectedModelId")
                .or_else(|| meta_kv.get("selected_model_id"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(ToString::to_string);
    let reasoning_effort = normalize_reasoning_effort(
        draft_kv
            .get("reasoning_effort")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                meta_kv
                    .get("reasoningEffort")
                    .or_else(|| meta_kv.get("reasoning_effort"))
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            }),
    );
    let persisted_cursor = draft_kv
        .get("projection_cursor")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    let live_seq = conversation_projection_sequence(store, conversation_id);
    let updated_at_ms = draft_kv
        .get("updated_at_ms")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);

    let permission_profile = normalize_permission_profile(
        meta_kv
            .get("permissionProfile")
            .or_else(|| meta_kv.get("permission_profile"))
            .and_then(|v| v.as_str()),
    )
    .to_string();
    let plan_mode = is_plan_mode(store, conversation_id);

    ConversationControlState {
        draft_text,
        draft_attachments,
        permission_profile,
        plan_mode,
        projection_cursor: persisted_cursor.max(live_seq),
        model_override,
        reasoning_effort,
        updated_at_ms,
    }
}

/// Load background subagent task summaries for `conversation_id` from SQLite `durable_task`
/// records matching `parent_session_id == conversation_id`, sorted with running tasks first
/// and then most-recent `updated_at_ms` descending.
pub fn load_conversation_background_tasks(
    store: &Store,
    conversation_id: &str,
) -> Vec<BackgroundTaskSummary> {
    if store.get_session(conversation_id).ok().flatten().is_none() {
        return Vec::new();
    }
    let Ok(records) = store.list_module_records::<Value>("durable_task") else {
        return Vec::new();
    };
    let mut tasks = Vec::new();
    for rec in records {
        let parent = rec
            .get("parent_session_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if parent != conversation_id {
            continue;
        }
        let Some(id) = rec
            .get("task_id")
            .or_else(|| rec.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
        else {
            continue;
        };
        let role = rec
            .get("role")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("subagent")
            .to_string();
        let title = rec
            .get("role")
            .or_else(|| rec.get("title"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| id.clone());
        let status = rec
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("running")
            .trim()
            .to_ascii_lowercase();
        let summary = rec
            .get("last_event_summary")
            .or_else(|| rec.get("output_summary"))
            .or_else(|| rec.get("error"))
            .or_else(|| rec.get("output"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(240).collect::<String>());
        let active_tool = rec
            .get("active_tool")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let steps = rec.get("steps").and_then(Value::as_u64).unwrap_or(0) as u32;
        let parent_task_id = rec
            .get("parent_task_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let child_session_id = rec
            .get("session_id")
            .or_else(|| rec.get("child_session_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let worktree_path = rec
            .get("worktree_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let branch = rec
            .get("branch")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let updated_at_ms = rec
            .get("updated_at_ms")
            .or_else(|| rec.get("ended_at_ms"))
            .or_else(|| rec.get("started_at_ms"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        tasks.push(BackgroundTaskSummary {
            id,
            title,
            role,
            status,
            kind: "subagent".to_string(),
            summary,
            active_tool,
            steps,
            parent_task_id,
            child_session_id,
            worktree_path,
            branch,
            updated_at_ms,
        });
    }
    tasks.sort_by(|a, b| {
        let a_running = a.status == "running";
        let b_running = b.status == "running";
        b_running
            .cmp(&a_running)
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    tasks
}

/// Produce a full `ConversationSnapshot` combining live in-memory execution state
/// (`live_turn`, `pending_interactions`, `phase`, `revision`), durable `ConversationControlState`,
/// and durable background subagent tasks (`background_tasks`).
pub fn hydrated_conversation_snapshot(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
) -> ConversationSnapshot {
    let control = load_conversation_control_state(store, conversation_id);
    let mut snapshot = runtime.snapshot_with_control(conversation_id, control);
    snapshot.background_tasks = load_conversation_background_tasks(store, conversation_id);
    snapshot
}

/// Validate and atomically persist a partial patch to `ConversationControlState`,
/// synchronizing SQLite KV (`session_draft:<id>`, `session_meta:<id>`, plan mode) and
/// the in-memory `ConversationRuntime`, then returning the updated `ConversationSnapshot`.
pub fn patch_conversation_control_state(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
    patch: &Value,
) -> Result<ConversationSnapshot, (&'static str, String)> {
    let mut state = load_conversation_control_state(store, conversation_id);

    // 1. Validate permission_profile strictly BEFORE mutating anything.
    let mut meta_dirty = false;
    let mut model_changed = false;
    let mut reasoning_changed = false;
    if let Some(raw_val) = patch
        .get("permission_profile")
        .or_else(|| patch.get("permissionProfile"))
    {
        let Some(raw_perm) = raw_val.as_str() else {
            return Err((
                "invalid_permission_profile",
                "permission_profile must be a string ('cautious' or 'allow_all')".to_string(),
            ));
        };
        let parsed = PermissionProfile::parse_strict(raw_perm)
            .map_err(|err| ("invalid_permission_profile", err))?;
        state.permission_profile = parsed.as_str().to_string();
        meta_dirty = true;
    }

    // 2. Apply draft text / attachments / model overrides / projection cursor.
    if let Some(v) = patch
        .get("draft_text")
        .or_else(|| patch.get("draftText"))
        .and_then(|v| v.as_str())
    {
        state.draft_text = v.to_string();
    }
    if let Some(arr) = patch
        .get("draft_attachments")
        .or_else(|| patch.get("draftAttachments"))
        .and_then(|v| v.as_array())
    {
        state.draft_attachments = arr.clone();
    }
    if let Some(val) = patch
        .get("model_override")
        .or_else(|| patch.get("modelOverride"))
    {
        state.model_override = val
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        model_changed = true;
        meta_dirty = true;
    }
    if let Some(val) = patch
        .get("reasoning_effort")
        .or_else(|| patch.get("reasoningEffort"))
    {
        state.reasoning_effort = normalize_reasoning_effort(val.as_str());
        reasoning_changed = true;
        meta_dirty = true;
    }
    if let Some(cursor) = patch
        .get("projection_cursor")
        .or_else(|| patch.get("projectionCursor"))
        .and_then(|v| v.as_u64())
    {
        let reset = patch
            .get("reset_cursor")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        state.projection_cursor = if reset {
            cursor
        } else {
            state.projection_cursor.max(cursor)
        };
    }

    let mut plan_changed = None;
    if let Some(enabled) = patch
        .get("plan_mode")
        .or_else(|| patch.get("planMode"))
        .and_then(|v| v.as_bool())
    {
        state.plan_mode = enabled;
        plan_changed = Some(enabled);
    }

    state.updated_at_ms = now_ms();

    // 3. Persist to SQLite KV.
    let draft_payload = json!({
        "draft_text": state.draft_text,
        "draft_attachments": state.draft_attachments,
        "model_override": state.model_override,
        "reasoning_effort": state.reasoning_effort,
        "projection_cursor": state.projection_cursor,
        "updated_at_ms": state.updated_at_ms,
    });
    store
        .set_kv(&session_draft_key(conversation_id), &draft_payload)
        .map_err(|e| ("storage_error", e.to_string()))?;

    if meta_dirty {
        let meta_key = session_meta_key(conversation_id);
        let mut meta = store
            .get_kv(&meta_key)
            .ok()
            .flatten()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        meta.insert(
            "permissionProfile".to_string(),
            Value::String(state.permission_profile.clone()),
        );
        if model_changed {
            match &state.model_override {
                Some(m) => {
                    meta.insert("selectedModelId".to_string(), Value::String(m.clone()));
                    meta.remove("selected_model_id");
                }
                None => {
                    meta.remove("selectedModelId");
                    meta.remove("selected_model_id");
                }
            }
        }
        if reasoning_changed {
            match &state.reasoning_effort {
                Some(r) => {
                    meta.insert("reasoningEffort".to_string(), Value::String(r.clone()));
                    meta.remove("reasoning_effort");
                }
                None => {
                    meta.remove("reasoningEffort");
                    meta.remove("reasoning_effort");
                }
            }
        }
        store
            .set_kv(&meta_key, &Value::Object(meta))
            .map_err(|e| ("storage_error", e.to_string()))?;
    }

    if let Some(enabled) = plan_changed {
        set_plan_mode(store, conversation_id, enabled)
            .map_err(|e| ("storage_error", e.to_string()))?;
    }

    // 4. Sync into in-memory ConversationRuntime (bumps revision monotonically).
    runtime.set_control_state(conversation_id, state.clone());
    let mut snapshot = runtime.snapshot_with_control(conversation_id, state);
    snapshot.background_tasks = load_conversation_background_tasks(store, conversation_id);
    Ok(snapshot)
}

/// Delete all `durable_task` records whose `parent_session_id == conversation_id`
/// along with any child subagent sessions they reference.
pub fn cleanup_conversation_durable_tasks(store: &Store, conversation_id: &str) -> usize {
    let Ok(records) = store.list_module_records::<Value>("durable_task") else {
        return 0;
    };
    let mut removed = 0usize;
    for rec in records {
        let parent = rec
            .get("parent_session_id")
            .and_then(Value::as_str)
            .unwrap_or("");
        if parent != conversation_id {
            continue;
        }
        if let Some(task_id) = rec
            .get("task_id")
            .or_else(|| rec.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if store.delete_module_record("durable_task", task_id).is_ok() {
                removed += 1;
            }
        }
        if let Some(child_sid) = rec
            .get("session_id")
            .or_else(|| rec.get("child_session_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != conversation_id)
        {
            let _ = store.delete_session(child_sid);
        }
    }
    removed
}

/// Remove persisted draft state and clear runtime state when a conversation is deleted.
pub fn delete_conversation_control_state(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
) {
    let _ = store.delete_kv(&session_draft_key(conversation_id));
    runtime.delete_conversation(conversation_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_state_persists_drafts_permissions_plan_mode_and_monotonic_cursor() {
        let store = Store::open_in_memory().unwrap();
        let runtime = ConversationRuntime::new();
        let conv_id = "conv-ctrl-1";

        let initial = hydrated_conversation_snapshot(&store, &runtime, conv_id);
        assert_eq!(initial.control.draft_text, "");
        assert_eq!(initial.control.permission_profile, "cautious");
        assert!(!initial.control.plan_mode);
        assert_eq!(initial.control.projection_cursor, 0);

        // Reject invalid permission profile without mutating anything.
        let err = patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({
                "permission_profile": "yolo_mode",
                "draft_text": "should not persist"
            }),
        )
        .unwrap_err();
        assert_eq!(err.0, "invalid_permission_profile");
        assert_eq!(load_conversation_control_state(&store, conv_id).draft_text, "");

        // Valid atomic patch updates SQLite KV, plan_mode, session_meta, and runtime snapshot.
        let updated = patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({
                "draft_text": "WIP prompt",
                "draft_attachments": [{"name": "spec.md"}],
                "permission_profile": "allow_all",
                "plan_mode": true,
                "projection_cursor": 42,
                "model_override": "gpt-5",
                "reasoning_effort": "high"
            }),
        )
        .unwrap();
        assert!(updated.revision >= 1);
        assert_eq!(updated.control.draft_text, "WIP prompt");
        assert_eq!(updated.control.draft_attachments.len(), 1);
        assert_eq!(updated.control.permission_profile, "allow_all");
        assert!(updated.control.plan_mode);
        assert_eq!(updated.control.projection_cursor, 42);
        assert_eq!(updated.control.model_override.as_deref(), Some("gpt-5"));
        assert_eq!(updated.control.reasoning_effort.as_deref(), Some("high"));
        assert!(is_plan_mode(&store, conv_id));

        // Monotonic cursor never regresses unless reset_cursor is explicit.
        let regressed = patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({ "projection_cursor": 10 }),
        )
        .unwrap();
        assert_eq!(regressed.control.projection_cursor, 42);

        // Fresh runtime instance hydrates identically from SQLite.
        let fresh_runtime = ConversationRuntime::new();
        let rehydrated = hydrated_conversation_snapshot(&store, &fresh_runtime, conv_id);
        assert_eq!(rehydrated.control.draft_text, "WIP prompt");
        assert_eq!(rehydrated.control.permission_profile, "allow_all");
        assert!(rehydrated.control.plan_mode);
        assert_eq!(rehydrated.control.projection_cursor, 42);

        // Deletion cleans up draft KV and runtime state.
        delete_conversation_control_state(&store, &runtime, conv_id);
        let after_del = load_conversation_control_state(&store, conv_id);
        assert_eq!(after_del.draft_text, "");
    }

    #[test]
    fn rc13_rc20_projection_scope_and_clearing_snake_case_overrides() {
        let store = Store::open_in_memory().unwrap();
        let runtime = ConversationRuntime::new();
        let conv_id = "conv-rc13-20";

        // RC-13: conversation_projection_sequence reads Store::conversation_projection_scope
        let proj_scope = Store::conversation_projection_scope(conv_id);
        for _ in 0..3 {
            store
                .append_event(&proj_scope, "projection", json!({}), 100)
                .unwrap();
        }
        let loaded = load_conversation_control_state(&store, conv_id);
        assert_eq!(loaded.projection_cursor, 3);

        // RC-20: clearing model_override / reasoning_effort removes BOTH camelCase and snake_case keys
        store
            .set_kv(
                &session_meta_key(conv_id),
                &json!({
                    "selectedModelId": "gpt-5",
                    "selected_model_id": "gpt-5-legacy",
                    "reasoningEffort": "high",
                    "reasoning_effort": "medium"
                }),
            )
            .unwrap();
        let cleared = patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({
                "model_override": "",
                "reasoning_effort": "automatic"
            }),
        )
        .unwrap();
        assert!(cleared.control.model_override.is_none());
        assert!(cleared.control.reasoning_effort.is_none());
        let meta = store.get_kv(&session_meta_key(conv_id)).unwrap().unwrap();
        assert!(meta.get("selectedModelId").is_none());
        assert!(meta.get("selected_model_id").is_none());
        assert!(meta.get("reasoningEffort").is_none());
        assert!(meta.get("reasoning_effort").is_none());
        let rehydrated = load_conversation_control_state(&store, conv_id);
        assert!(rehydrated.model_override.is_none());
        assert!(rehydrated.reasoning_effort.is_none());
    }

    #[test]
    fn null_draft_override_does_not_shadow_meta_and_non_string_permission_is_rejected() {
        let store = Store::open_in_memory().unwrap();
        let runtime = ConversationRuntime::new();
        let conv_id = "conv-null-shadow";

        store
            .set_kv(
                &session_meta_key(conv_id),
                &json!({
                    "selectedModelId": "claude-opus-4-6",
                    "reasoningEffort": "high"
                }),
            )
            .unwrap();
        // Draft contains explicit JSON null for model_override & reasoning_effort
        store
            .set_kv(
                &session_draft_key(conv_id),
                &json!({
                    "draft_text": "hello",
                    "model_override": null,
                    "reasoning_effort": null
                }),
            )
            .unwrap();

        let loaded = load_conversation_control_state(&store, conv_id);
        assert_eq!(loaded.model_override.as_deref(), Some("claude-opus-4-6"));
        assert_eq!(loaded.reasoning_effort.as_deref(), Some("high"));

        // Non-string permission_profile must be rejected strictly
        let err = patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({"permission_profile": 123}),
        )
        .unwrap_err();
        assert_eq!(err.0, "invalid_permission_profile");
        let err2 = patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({"permissionProfile": true}),
        )
        .unwrap_err();
        assert_eq!(err2.0, "invalid_permission_profile");
    }

    #[test]
    fn hydrated_snapshot_populates_background_tasks_for_matching_conversation_only() {
        let store = Store::open_in_memory().unwrap();
        let runtime = ConversationRuntime::new();
        let conv_a = "conv-bg-a";
        let conv_b = "conv-bg-b";
        for cid in [conv_a, conv_b] {
            store
                .upsert_session(&nola_types::Session {
                    id: cid.to_string(),
                    title: cid.to_string(),
                    workspace_root: "/tmp".to_string(),
                    model_connection: None,
                    model_id: None,
                    created_at_ms: 1_000,
                    updated_at_ms: 1_000,
                })
                .unwrap();
        }

        // Completed newer task for conv_a
        store
            .put_module_record(
                "durable_task",
                "task-done-new",
                &json!({
                    "task_id": "task-done-new",
                    "role": "reviewer",
                    "session_id": "subagent:task-done-new",
                    "parent_session_id": conv_a,
                    "status": "completed",
                    "last_event_summary": "All checks passed",
                    "steps": 4,
                    "started_at_ms": 1_000,
                    "ended_at_ms": 5_000,
                    "worktree_path": "/tmp/wt-done",
                    "branch": "nola-task-done"
                }),
            )
            .unwrap();
        // Running older task for conv_a (must sort BEFORE completed task)
        store
            .put_module_record(
                "durable_task",
                "task-run-1",
                &json!({
                    "task_id": "task-run-1",
                    "role": "coder",
                    "session_id": "subagent:task-run-1",
                    "parent_session_id": conv_a,
                    "parent_task_id": "root-task-0",
                    "status": "Running",
                    "active_tool": "pty_exec",
                    "last_event_summary": "Running codex in worktree",
                    "steps": 2,
                    "started_at_ms": 2_000,
                    "worktree_path": "/tmp/wt-run",
                    "branch": "nola-task-run"
                }),
            )
            .unwrap();
        // Task belonging to conv_b (must NOT leak into conv_a)
        store
            .put_module_record(
                "durable_task",
                "task-other-conv",
                &json!({
                    "task_id": "task-other-conv",
                    "role": "other",
                    "session_id": "subagent:task-other-conv",
                    "parent_session_id": conv_b,
                    "status": "running",
                    "started_at_ms": 9_000
                }),
            )
            .unwrap();

        let snap = hydrated_conversation_snapshot(&store, &runtime, conv_a);
        assert_eq!(snap.schema_version, 1);
        assert_eq!(snap.background_tasks.len(), 2);

        // Running task comes first
        let first = &snap.background_tasks[0];
        assert_eq!(first.id, "task-run-1");
        assert_eq!(first.title, "coder");
        assert_eq!(first.role, "coder");
        assert_eq!(first.status, "running");
        assert_eq!(first.kind, "subagent");
        assert_eq!(first.active_tool.as_deref(), Some("pty_exec"));
        assert_eq!(first.steps, 2);
        assert_eq!(first.parent_task_id.as_deref(), Some("root-task-0"));
        assert_eq!(
            first.child_session_id.as_deref(),
            Some("subagent:task-run-1")
        );
        assert_eq!(first.worktree_path.as_deref(), Some("/tmp/wt-run"));
        assert_eq!(first.branch.as_deref(), Some("nola-task-run"));
        assert_eq!(
            first.summary.as_deref(),
            Some("Running codex in worktree")
        );
        assert_eq!(first.updated_at_ms, 2_000);

        // Completed task comes second
        let second = &snap.background_tasks[1];
        assert_eq!(second.id, "task-done-new");
        assert_eq!(second.status, "completed");
        assert_eq!(second.updated_at_ms, 5_000);
        assert_eq!(second.summary.as_deref(), Some("All checks passed"));

        // Deleting conv_a must immediately suppress ghost background_tasks even before
        // durable_task cleanup, and cleanup_conversation_durable_tasks must remove only conv_a tasks.
        store.delete_session(conv_a).unwrap();
        let ghost_snap = hydrated_conversation_snapshot(&store, &runtime, conv_a);
        assert!(ghost_snap.background_tasks.is_empty());

        let removed = cleanup_conversation_durable_tasks(&store, conv_a);
        assert_eq!(removed, 2);
        let remaining: Vec<Value> = store.list_module_records("durable_task").unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(
            remaining[0].get("parent_session_id").and_then(Value::as_str),
            Some(conv_b)
        );
    }
}
