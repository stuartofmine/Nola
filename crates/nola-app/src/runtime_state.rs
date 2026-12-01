// SPDX-License-Identifier: Apache-2.0
//! Authoritative Rust persistence & hydration bridge for `ConversationControlState`
//! (per-conversation drafts, permission profile, plan mode, projection cursor, and model overrides).
//!
//! All platforms (Web, macOS, iOS, Android, CLI/TUI) read and patch conversation control state
//! through this module so no client needs to maintain divergent local draft/mode state machines.

use nola_engine::{
    is_plan_mode, set_plan_mode, ConversationControlState, ConversationRuntime,
    ConversationSnapshot,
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
        .or_else(|| meta_kv.get("selectedModelId"))
        .or_else(|| meta_kv.get("selected_model_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let reasoning_effort = normalize_reasoning_effort(
        draft_kv
            .get("reasoning_effort")
            .or_else(|| meta_kv.get("reasoningEffort"))
            .or_else(|| meta_kv.get("reasoning_effort"))
            .and_then(|v| v.as_str()),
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

/// Produce a full `ConversationSnapshot` combining live in-memory execution state
/// (`live_turn`, `pending_interactions`, `phase`, `revision`) with durable `ConversationControlState`.
pub fn hydrated_conversation_snapshot(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
) -> ConversationSnapshot {
    let control = load_conversation_control_state(store, conversation_id);
    runtime.snapshot_with_control(conversation_id, control)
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
    if let Some(raw_perm) = patch
        .get("permission_profile")
        .or_else(|| patch.get("permissionProfile"))
        .and_then(|v| v.as_str())
    {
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
    Ok(runtime.snapshot_with_control(conversation_id, state))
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
}
