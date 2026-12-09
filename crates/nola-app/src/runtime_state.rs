// SPDX-License-Identifier: Apache-2.0
//! Authoritative Rust persistence & hydration bridge for `ConversationControlState`
//! (per-conversation drafts, permission profile, plan mode, projection cursor, and model overrides).
//!
//! All platforms (Web, macOS, iOS, Android, CLI/TUI) read and patch conversation control state
//! through this module so no client needs to maintain divergent local draft/mode state machines.

use crate::json_args::JsonValueExt;
use nola_engine::{
    is_plan_mode, BackgroundTaskSummary, ConversationControlState,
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

/// The stored profile owns a running turn. An older client can supply the
/// initial profile once, when opening a conversation with no saved choice.
pub(crate) fn permission_profile_for_turn(
    store: &Store,
    conversation_id: &str,
    initial: PermissionProfile,
) -> Result<PermissionProfile, nola_store::StoreError> {
    let key = session_meta_key(conversation_id);
    let read = |meta: &Value| -> Result<Option<PermissionProfile>, nola_store::StoreError> {
        meta.get("permissionProfile").or_else(|| meta.get("permission_profile"))
            .map(|value| PermissionProfile::parse_strict(value.as_str().unwrap_or(""))
                .map_err(nola_store::StoreError::Other)).transpose()
    };
    let read_conv_perm = |val: Option<Value>| -> Option<PermissionProfile> {
        val.as_ref()
            .and_then(Value::as_str)
            .and_then(|s| PermissionProfile::parse_strict(s).ok())
    };
    if let Some(profile) = store.get_kv(&key)?.as_ref().map(read).transpose()?.flatten() {
        return Ok(profile);
    }
    if let Some(profile) = read_conv_perm(store.get_kv(&format!("conv_perm:{conversation_id}"))?) {
        return Ok(profile);
    }
    store.with_write_tx(|tx| {
        if tx.get_kv(&format!("conversation_tombstone:{conversation_id}"))?.is_some() {
            return Err(nola_store::StoreError::Other("conversation_deleted".into()));
        }
        let mut meta = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
        if let Some(profile) = read(&meta)? { return Ok(profile); }
        if let Some(profile) = read_conv_perm(tx.get_kv(&format!("conv_perm:{conversation_id}"))?) {
            return Ok(profile);
        }
        let fields = meta.as_object_mut().ok_or_else(|| nola_store::StoreError::Other("invalid conversation metadata".into()))?;
        fields.insert("permissionProfile".into(), json!(initial.as_str()));
        tx.set_kv(&key, &meta)?;
        Ok(initial)
    })
}

/// Persist an explicit caller-supplied permission profile override (e.g. CLI `--yes` /
/// `--permission-profile` / `NOLA_PERMISSION_PROFILE`) onto `session_meta:{conversation_id}` so
/// stale `"cautious"` metadata on resumed sessions does not downgrade execution.
pub(crate) fn override_permission_profile_for_turn(
    store: &Store,
    conversation_id: &str,
    profile: PermissionProfile,
) -> Result<PermissionProfile, nola_store::StoreError> {
    let key = session_meta_key(conversation_id);
    store.with_write_tx(|tx| {
        if tx
            .get_kv(&format!("conversation_tombstone:{conversation_id}"))?
            .is_some()
        {
            return Err(nola_store::StoreError::Other("conversation_deleted".into()));
        }
        let mut meta = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
        let fields = meta
            .as_object_mut()
            .ok_or_else(|| nola_store::StoreError::Other("invalid conversation metadata".into()))?;
        fields.insert("permissionProfile".into(), json!(profile.as_str()));
        fields.remove("permission_profile");
        tx.set_kv(&key, &meta)?;
        let perm_key = format!("conv_perm:{conversation_id}");
        if tx.get_kv(&perm_key)?.is_some() {
            tx.set_kv(&perm_key, &json!(profile.as_str()))?;
        }
        Ok(profile)
    })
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

    let draft_text = draft_kv.str_or(&["draft_text"], "")
        .to_string();
    let draft_attachments = draft_kv.arr_any(&["draft_attachments"])
        .cloned()
        .unwrap_or_default();
    let model_override = draft_kv.str_non_empty(&["model_override"])
        .or_else(|| {
            meta_kv.str_non_empty(&["selectedModelId", "selected_model_id"])
        })
        .map(ToString::to_string)
        .or_else(|| {
            store
                .get_session(conversation_id)
                .ok()
                .flatten()
                .and_then(|s| s.model_id)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    let reasoning_effort = normalize_reasoning_effort(
        draft_kv.str_non_empty(&["reasoning_effort"])
            .or_else(|| {
                meta_kv.str_non_empty(&["reasoningEffort", "reasoning_effort"])
            }),
    );
    let persisted_cursor = draft_kv.u64_any(&["projection_cursor"])
        .unwrap_or(0);
    let live_seq = conversation_projection_sequence(store, conversation_id);
    let updated_at_ms = draft_kv.i64_any(&["updated_at_ms"])
        .unwrap_or(0);

    let explicit_perm = meta_kv
        .get("permissionProfile")
        .or_else(|| meta_kv.get("permission_profile"));
    let permission_profile = match explicit_perm {
        Some(v) if !v.is_null() && v.as_str().map(str::trim) != Some("") => {
            normalize_permission_profile(v.as_str())
        }
        _ => {
            // Read-through fallback for existing 2.0.0 DBs that only wrote `conv_perm:<id>` or `conv_settings:<id>`.
            let legacy_perm = store
                .get_kv(&format!("conv_perm:{conversation_id}"))
                .ok()
                .flatten()
                .and_then(|v| v.as_str().and_then(|s| PermissionProfile::parse_strict(s).ok()))
                .or_else(|| {
                    store
                        .get_kv(&format!("conv_settings:{conversation_id}"))
                        .ok()
                        .flatten()
                        .and_then(|v| match v {
                            Value::String(raw) => serde_json::from_str::<Value>(&raw).ok(),
                            other => Some(other),
                        })
                        .and_then(|settings| {
                            settings
                                .str_any(&[
                                    "permissionModeRawValue",
                                    "permissionProfile",
                                    "permission_profile",
                                ])
                                .and_then(|s| PermissionProfile::parse_strict(s).ok())
                        })
                });
            legacy_perm
                .map(|p| p.as_canonical_str())
                .unwrap_or_else(|| {
                    crate::web_api::global_default_permission_profile(store).as_canonical_str()
                })
        }
    }
    .to_string();
    let plan_mode = is_plan_mode(store, conversation_id);

    ConversationControlState {
        draft_text,
        draft_attachments,
        draft_experts: draft_kv["draft_experts"].as_array().cloned().unwrap_or_default(),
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
        let parent = rec.str_or(&["parent_session_id"], "");
        if parent != conversation_id {
            continue;
        }
        let Some(id) = rec.str_non_empty(&["task_id", "id"])
            .map(ToString::to_string)
        else {
            continue;
        };
        let role = rec.str_non_empty(&["role"])
            .unwrap_or("subagent")
            .to_string();
        let title = rec.str_non_empty(&["role", "title"])
            .map(ToString::to_string)
            .unwrap_or_else(|| id.clone());
        let status = rec.str_or(&["status"], "running")
            .trim()
            .to_ascii_lowercase();
        let summary = rec.str_non_empty(&["last_event_summary", "output_summary", "error", "output", "prompt_summary", "prompt"])
            .map(|s| s.chars().take(240).collect::<String>());
        let active_tool = rec.str_non_empty(&["active_tool"])
            .map(ToString::to_string);
        let steps = rec.u64_any(&["steps"]).unwrap_or(0) as u32;
        let parent_task_id = rec.str_non_empty(&["parent_task_id"])
            .map(ToString::to_string);
        let child_session_id = rec.str_non_empty(&["session_id", "child_session_id"])
            .map(ToString::to_string);
        let worktree_path = rec.str_non_empty(&["worktree_path"])
            .map(ToString::to_string);
        let branch = rec.str_non_empty(&["branch"])
            .map(ToString::to_string);
        let updated_at_ms = rec.i64_any(&["updated_at_ms", "ended_at_ms", "started_at_ms"])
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
    tasks.extend(crate::orchestrator::list_background_task_summaries(
        store,
        conversation_id,
    ));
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
    let field = |snake: &str, camel: &str| patch.get(snake).or_else(|| patch.get(camel));
    let permission = field("permission_profile", "permissionProfile")
        .map(|value| {
            let raw = value.as_str().ok_or((
                "invalid_permission_profile",
                "permission_profile must be a string".to_owned(),
            ))?;
            PermissionProfile::parse_strict(raw)
                .map_err(|error| ("invalid_permission_profile", error))
        })
        .transpose()?;
    let model = field("model_override", "modelOverride");
    let reasoning = field("reasoning_effort", "reasoningEffort");
    let patched_model_override: Option<Option<String>> = model.map(|raw| {
        raw.as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    });
    let _guard = conversation_commit_guard();
    let exists = store
        .with_write_tx(|tx| {
            if tx
                .get_kv(&format!("conversation_tombstone:{conversation_id}"))?
                .is_some()
            {
                return Ok(false);
            }
            let draft_key = session_draft_key(conversation_id);
            let mut draft = tx.get_kv(&draft_key)?.unwrap_or_else(|| json!({}));
            if !draft.is_object() {
                return Err(nola_store::StoreError::Other(
                    "invalid conversation draft".into(),
                ));
            }
            if let Some(text) = field("draft_text", "draftText").and_then(Value::as_str) {
                draft["draft_text"] = json!(text);
            }
            if let Some(attachments) =
                field("draft_attachments", "draftAttachments").filter(|v| v.is_array())
            {
                draft["draft_attachments"] = attachments.clone();
            }
            if let Some(experts) = field("draft_experts", "draftExperts").filter(|v| v.is_array()) {
                draft["draft_experts"] = experts.clone();
            }
            if let Some(cursor) =
                field("projection_cursor", "projectionCursor").and_then(Value::as_u64)
            {
                let reset = patch["reset_cursor"].as_bool().unwrap_or(false);
                draft["projection_cursor"] = json!(if reset {
                    cursor
                } else {
                    cursor.max(draft["projection_cursor"].as_u64().unwrap_or(0))
                });
            }
            if permission.is_some() || model.is_some() || reasoning.is_some() {
                let meta_key = session_meta_key(conversation_id);
                let mut meta = tx.get_kv(&meta_key)?.unwrap_or_else(|| json!({}));
                let fields = meta.as_object_mut().ok_or_else(|| {
                    nola_store::StoreError::Other("invalid conversation metadata".into())
                })?;
                if let Some(profile) = permission {
                    fields.insert("permissionProfile".into(), json!(profile.as_str()));
                    fields.remove("permission_profile");
                    let perm_key = format!("conv_perm:{conversation_id}");
                    if tx.get_kv(&perm_key)?.is_some() {
                        tx.set_kv(&perm_key, &json!(profile.as_str()))?;
                    }
                }
                for (incoming, draft_key, meta_key, alias) in [
                    (
                        model,
                        "model_override",
                        "selectedModelId",
                        "selected_model_id",
                    ),
                    (
                        reasoning,
                        "reasoning_effort",
                        "reasoningEffort",
                        "reasoning_effort",
                    ),
                ] {
                    if let Some(raw) = incoming {
                        let value = if draft_key == "reasoning_effort" {
                            normalize_reasoning_effort(raw.as_str())
                        } else {
                            raw.as_str()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned)
                        };
                        draft[draft_key] = json!(value);
                        fields.remove(alias);
                        if let Some(value) = value {
                            fields.insert(meta_key.into(), Value::String(value));
                        } else {
                            fields.remove(meta_key);
                        }
                    }
                }
                tx.set_kv(&meta_key, &meta)?;
            }
            draft["updated_at_ms"] = json!(now_ms());
            tx.set_kv(&draft_key, &draft)?;
            if let Some(enabled) = field("plan_mode", "planMode").and_then(Value::as_bool) {
                tx.set_kv(&format!("plan_mode:{conversation_id}"), &json!(enabled))?;
            }
            Ok(true)
        })
        .map_err(|error| ("storage_error", error.to_string()))?;
    if !exists {
        return Err((
            "conversation_not_found",
            "Conversation no longer exists".into(),
        ));
    }
    if let Some(next_model_id) = patched_model_override {
        if let Ok(Some(mut sess)) = store.get_session(conversation_id) {
            if sess.model_id != next_model_id {
                sess.model_id = next_model_id;
                sess.updated_at_ms = now_ms();
                let _ = store.upsert_session(&sess);
            }
        }
    }
    let state = load_conversation_control_state(store, conversation_id);
    runtime.set_control_state(conversation_id, state.clone());
    if permission == Some(PermissionProfile::AllowAll) {
        runtime.interactions().approve_all_pending(conversation_id);
    }
    let mut snapshot = runtime.snapshot_with_control(conversation_id, state);
    drop(_guard);
    snapshot.background_tasks = load_conversation_background_tasks(store, conversation_id);
    Ok(snapshot)
}

/// Clear any explicit per-conversation permission profile override so the conversation
/// inherits the global default profile without leaving stale `conv_perm:<id>` values behind.
pub(crate) fn clear_conversation_permission_override(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
) -> Result<(), (&'static str, String)> {
    let _guard = conversation_commit_guard();
    let exists = store
        .with_write_tx(|tx| {
            if tx
                .get_kv(&format!("conversation_tombstone:{conversation_id}"))?
                .is_some()
            {
                return Ok(false);
            }
            let meta_key = session_meta_key(conversation_id);
            if let Some(mut meta) = tx.get_kv(&meta_key)? {
                if let Some(fields) = meta.as_object_mut() {
                    let removed_camel = fields.remove("permissionProfile").is_some();
                    let removed_snake = fields.remove("permission_profile").is_some();
                    if removed_camel || removed_snake {
                        tx.set_kv(&meta_key, &meta)?;
                    }
                }
            }
            let perm_key = format!("conv_perm:{conversation_id}");
            if tx.get_kv(&perm_key)?.is_some() {
                tx.set_kv(&perm_key, &Value::Null)?;
            }
            Ok(true)
        })
        .map_err(|error| ("storage_error", error.to_string()))?;
    if !exists {
        return Err((
            "conversation_not_found",
            "Conversation no longer exists".into(),
        ));
    }
    let state = load_conversation_control_state(store, conversation_id);
    runtime.set_control_state(conversation_id, state);
    Ok(())
}

/// Synchronize `session_draft:<id>`, `session_meta:<id>`, `plan_mode:<id>`, and the in-memory
/// `ConversationRuntime` after a legacy configuration/permission/plan writer mutates state,
/// ensuring stale draft fields never shadow newer writes.
pub(crate) fn sync_control_state_after_legacy_write(
    store: &Store,
    runtime: &ConversationRuntime,
    conv_id: &str,
    model_override: Option<Option<&str>>,
    reasoning_effort: Option<Option<&str>>,
    permission_profile: Option<&str>,
    plan_mode: Option<bool>,
) {
    let _guard = conversation_commit_guard();
    let committed = store
        .with_write_tx(|tx| {
            if tx
                .get_kv(&format!("conversation_tombstone:{conv_id}"))?
                .is_some()
            {
                return Ok(false);
            }
            let draft_key = session_draft_key(conv_id);
            let mut draft = tx
                .get_kv(&draft_key)?
                .filter(|v| v.is_object())
                .unwrap_or_else(|| json!({}));
            let mut draft_dirty = false;
            let mut meta_dirty = false;
            let meta_key = session_meta_key(conv_id);
            let mut meta = if model_override.is_some()
                || reasoning_effort.is_some()
                || permission_profile.is_some()
            {
                tx.get_kv(&meta_key)?
                    .filter(|v| v.is_object())
                    .unwrap_or_else(|| json!({}))
            } else {
                Value::Null
            };

            if let Some(model_opt) = model_override {
                let normalized = model_opt
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned);
                draft["model_override"] = json!(normalized);
                draft_dirty = true;
                if let Some(fields) = meta.as_object_mut() {
                    fields.remove("selected_model_id");
                    if let Some(val) = normalized {
                        fields.insert("selectedModelId".into(), Value::String(val));
                    } else {
                        fields.remove("selectedModelId");
                    }
                    meta_dirty = true;
                }
            }

            if let Some(effort_opt) = reasoning_effort {
                let normalized = normalize_reasoning_effort(effort_opt);
                draft["reasoning_effort"] = json!(normalized);
                draft_dirty = true;
                if let Some(fields) = meta.as_object_mut() {
                    fields.remove("reasoning_effort");
                    if let Some(val) = normalized {
                        fields.insert("reasoningEffort".into(), Value::String(val));
                    } else {
                        fields.remove("reasoningEffort");
                    }
                    meta_dirty = true;
                }
            }

            if let Some(raw_perm) = permission_profile {
                if let Ok(parsed) = PermissionProfile::parse_strict(raw_perm) {
                    if let Some(fields) = meta.as_object_mut() {
                        fields.insert("permissionProfile".into(), json!(parsed.as_str()));
                        fields.remove("permission_profile");
                        meta_dirty = true;
                    }
                }
            }

            if meta_dirty {
                tx.set_kv(&meta_key, &meta)?;
            }
            if draft_dirty {
                draft["updated_at_ms"] = json!(now_ms());
                tx.set_kv(&draft_key, &draft)?;
            }
            if let Some(enabled) = plan_mode {
                tx.set_kv(&format!("plan_mode:{conv_id}"), &json!(enabled))?;
            }
            Ok(true)
        })
        .unwrap_or(false);
    if committed {
        let state = load_conversation_control_state(store, conv_id);
        runtime.set_control_state(conv_id, state);
        if permission_profile
            .and_then(|p| PermissionProfile::parse_strict(p).ok())
            == Some(PermissionProfile::AllowAll)
        {
            runtime.interactions().approve_all_pending(conv_id);
        }
    }
}

/// Delete all `durable_task` records whose `parent_session_id == conversation_id`
/// along with any child subagent sessions they reference.
// Serialize publishing committed control changes into a shared in-process runtime with deletion.
static CONTROL_COMMITS: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn conversation_commit_guard() -> std::sync::MutexGuard<'static, ()> {
    CONTROL_COMMITS.lock().unwrap_or_else(|err| err.into_inner())
}

pub fn delete_conversation_control_state(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
) -> Result<(), nola_store::StoreError> {
    let _guard = conversation_commit_guard();
    for owner in store.delete_session_tree(conversation_id)? {
        runtime.delete_conversation(&owner);
    }
    Ok(())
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
        assert_eq!(initial.control.permission_profile, "workspace_auto");
        assert_eq!(permission_profile_for_turn(&store, "fresh-turn", PermissionProfile::AllowAll).unwrap(), PermissionProfile::AllowAll);
        patch_conversation_control_state(&store, &runtime, "fresh-turn", &json!({"permission_profile":"cautious"})).unwrap();
        assert_eq!(permission_profile_for_turn(&store, "fresh-turn", PermissionProfile::AllowAll).unwrap(), PermissionProfile::Cautious);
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
        std::thread::scope(|scope| {
            scope.spawn(|| patch_conversation_control_state(&store, &runtime, conv_id, &json!({"draft_text":"new","projection_cursor":99})).unwrap());
            scope.spawn(|| patch_conversation_control_state(&store, &runtime, conv_id, &json!({"reasoning_effort":"low","permission_profile":"cautious","projection_cursor":46})).unwrap());
        });
        let merged = load_conversation_control_state(&store, conv_id);
        assert_eq!((merged.draft_text.as_str(), merged.projection_cursor, merged.permission_profile.as_str()), ("new", 99, "cautious"));
        delete_conversation_control_state(&store, &runtime, conv_id).unwrap();
        assert_eq!(patch_conversation_control_state(&store, &runtime, conv_id, &json!({"draft_text":"late"})).unwrap_err().0, "conversation_not_found");
        assert!(store.get_kv(&session_draft_key(conv_id)).unwrap().is_none());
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

        // The same commit removes owned child tasks and tombstones their sessions.
        store.delete_session(conv_a).unwrap();
        let ghost_snap = hydrated_conversation_snapshot(&store, &runtime, conv_a);
        assert!(ghost_snap.background_tasks.is_empty());

        assert!(store.get_kv("conversation_tombstone:subagent:task-run-1").unwrap().is_some());
        let remaining: Vec<Value> = store.list_module_records("durable_task").unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(
            remaining[0].get("parent_session_id").and_then(Value::as_str),
            Some(conv_b)
        );
    }

    #[test]
    fn patch_runtime_state_syncs_session_model_id_and_conv_perm_and_falls_back_to_session_model() {
        let store = Store::open_in_memory().unwrap();
        let runtime = ConversationRuntime::new();
        let conv_id = "conv-sync-1";

        store
            .upsert_session(&nola_types::Session {
                id: conv_id.to_string(),
                title: "Sync Test".to_string(),
                workspace_root: "/tmp".to_string(),
                model_connection: None,
                model_id: Some("gpt-4o-initial".to_string()),
                created_at_ms: 1_000,
                updated_at_ms: 1_000,
            })
            .unwrap();
        store
            .set_kv(&format!("conv_perm:{conv_id}"), &json!("cautious"))
            .unwrap();

        // Fallback to sessions.model_id when session_draft and session_meta have no override.
        let initial = load_conversation_control_state(&store, conv_id);
        assert_eq!(initial.model_override.as_deref(), Some("gpt-4o-initial"));

        // PATCH /runtime-state syncs sessions.model_id and conv_perm:<id>.
        let patched = patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({
                "model_override": "claude-sonnet-4-5",
                "permission_profile": "allow_all",
                "reasoning_effort": "high"
            }),
        )
        .unwrap();
        assert_eq!(
            patched.control.model_override.as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(
            store
                .get_session(conv_id)
                .unwrap()
                .unwrap()
                .model_id
                .as_deref(),
            Some("claude-sonnet-4-5")
        );
        assert_eq!(
            store
                .get_kv(&format!("conv_perm:{conv_id}"))
                .unwrap()
                .unwrap(),
            json!("allow_all")
        );

        // Legacy write sync overwrites stale session_draft fields so runtime snapshot never lags.
        sync_control_state_after_legacy_write(
            &store,
            &runtime,
            conv_id,
            Some(Some("gpt-5-mini")),
            Some(Some("low")),
            Some("cautious"),
            Some(true),
        );
        let snap = hydrated_conversation_snapshot(&store, &runtime, conv_id);
        assert_eq!(snap.control.model_override.as_deref(), Some("gpt-5-mini"));
        assert_eq!(snap.control.reasoning_effort.as_deref(), Some("low"));
        assert_eq!(snap.control.permission_profile, "cautious");
        assert!(snap.control.plan_mode);

        // Clearing model_override via PATCH /runtime-state clears sessions.model_id as well.
        let cleared = patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({ "model_override": "" }),
        )
        .unwrap();
        assert!(cleared.control.model_override.is_none());
        assert!(store.get_session(conv_id).unwrap().unwrap().model_id.is_none());
    }

    #[test]
    fn batch1_control_state_global_fallback_override_and_approve_all_pending() {
        let store = Store::open_in_memory().unwrap();
        let runtime = ConversationRuntime::new();
        let conv_id = "conv-batch1-ctrl";

        // Global fallback from agent_settings.permission_profile when session meta has none.
        store
            .set_kv("agent_settings", &json!({"permission_profile": "allow_all"}))
            .unwrap();
        assert_eq!(
            load_conversation_control_state(&store, conv_id).permission_profile,
            "allow_all"
        );

        // Explicit override replaces stale cautious profile on resumed sessions.
        store
            .set_kv(&session_meta_key(conv_id), &json!({"permissionProfile": "cautious"}))
            .unwrap();
        assert_eq!(
            permission_profile_for_turn(&store, conv_id, PermissionProfile::AllowAll).unwrap(),
            PermissionProfile::Cautious
        );
        assert_eq!(
            override_permission_profile_for_turn(&store, conv_id, PermissionProfile::AllowAll)
                .unwrap(),
            PermissionProfile::AllowAll
        );
        assert_eq!(
            load_conversation_control_state(&store, conv_id).permission_profile,
            "allow_all"
        );

        // Patching permission_profile -> allow_all approves all queued pending approvals!
        store
            .set_kv(&session_meta_key(conv_id), &json!({"permissionProfile": "cautious"}))
            .unwrap();
        let rx = runtime.interactions().register_approval(
            "req-allow-all".into(),
            conv_id.into(),
            "bash".into(),
            "cwd:/ws|command:cargo build".into(),
            "cautious".into(),
            json!({"command": "cargo build"}),
            now_ms() + 60_000,
        );
        patch_conversation_control_state(
            &store,
            &runtime,
            conv_id,
            &json!({"permission_profile": "allow_all"}),
        )
        .unwrap();
        assert_eq!(rx.try_recv().unwrap(), true);
    }
}
