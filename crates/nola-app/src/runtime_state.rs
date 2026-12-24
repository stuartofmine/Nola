// SPDX-License-Identifier: Apache-2.0
//! Authoritative Rust persistence & hydration bridge for `ConversationControlState`
//! (per-conversation drafts, permission profile, plan mode, projection cursor, and model overrides).
//!
//! All platforms (Web, macOS, iOS, Android, CLI/TUI) read and patch conversation control state
//! through this module so no client needs to maintain divergent local draft/mode state machines.

use crate::json_args::JsonValueExt;
use nola_engine::{
    planning::decode_plan_mode, BackgroundTaskSummary, ConversationControlState, ConversationRuntime,
    ConversationSnapshot,
};
use nola_engine::conversation_title::{first_title, read_settings};
use nola_store::Store;
use nola_types::{now_ms, PermissionProfile};
use serde_json::{json, Value};

use crate::web_api::session_meta_key;

fn session_id_variants(id: &str) -> Vec<String> {
    let mut variants = vec![id.to_owned()];
    for variant in [id.to_ascii_lowercase(), id.to_ascii_uppercase()] {
        if !variants.contains(&variant) { variants.push(variant); }
    }
    variants
}

/// Native UUID casing varies. Inspect each distinct candidate once within
/// the same WAL snapshot, including the Bot binding used to resolve shadows.
pub(crate) fn get_session_case_insensitive(
    store: &Store, id: &str,
) -> Result<Option<nola_types::Session>, nola_store::StoreError> {
    store.with_read_snapshot(|view| {
        let mut candidates = Vec::new();
        for key in session_id_variants(id) {
            if let Some(session) = view.get_session(&key)? {
                candidates.push(session);
            }
        }
        if candidates.len() > 1 {
            for i in 0..candidates.len() {
                if crate::bot_conversation::binding_id(&|k| view.get_kv(k), &candidates[i].id)?.is_some() {
                    return Ok(Some(candidates.swap_remove(i)));
                }
            }
            candidates.sort_by_key(|s| std::cmp::Reverse(s.updated_at_ms));
        }
        Ok(candidates.into_iter().next())
    })
}

pub(crate) fn resolve_canonical_session_id(store: &Store, id: &str) -> String {
    get_session_case_insensitive(store, id).ok().flatten().map(|s| s.id).unwrap_or_else(|| id.to_owned())
}

pub(crate) fn parse_execution_backend(value: &Value) -> Option<&'static str> {
    match value.as_str()?.trim() {
        "nola-v2" => Some("nola"),
        id => nola_types::canonical_execution_backend_id(id),
    }
}

pub fn session_draft_key(conversation_id: &str) -> String {
    format!("session_draft:{conversation_id}")
}

/// Canonical reasoning-effort normalizer shared across Web, Daemon, CLI, and TUI.
/// `"automatic"` or empty strings clear the override (`None`); recognized levels normalize to lowercase,
/// and Android legacy tier aliases (`concise`/`balanced`/`detailed`) map to canonical effort levels.
pub fn normalize_reasoning_effort(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "" | "automatic" | "auto" | "default" => None,
        "concise" => Some("low".into()),
        "balanced" => Some("medium".into()),
        "detailed" => Some("high".into()),
        "none" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max" | "ultra" => Some(trimmed),
        _ => None,
    }
}

/// The stored profile owns a running turn. An older client can supply the
/// initial profile once, when opening a conversation with no saved choice.
pub(crate) fn permission_profile_for_turn(
    store: &Store,
    conversation_id: &str,
    initial: PermissionProfile,
) -> Result<PermissionProfile, nola_store::StoreError> {
    let conversation_id_owned = resolve_canonical_session_id(store, conversation_id);
    let conversation_id = conversation_id_owned.as_str();
    let key = session_meta_key(conversation_id);
    store.with_write_tx(|tx| {
        if tx
            .get_kv(&format!("conversation_tombstone:{conversation_id}"))?
            .is_some()
        {
            return Err(nola_store::StoreError::Other("conversation_deleted".into()));
        }
        if let Some(profile) = stored_permission(&|key| tx.get_kv(key), conversation_id)? {
            return Ok(profile);
        }
        let mut meta = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
        let fields = meta
            .as_object_mut()
            .ok_or_else(|| nola_store::StoreError::Other("invalid conversation metadata".into()))?;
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
    let conversation_id_owned = resolve_canonical_session_id(store, conversation_id);
    let conversation_id = conversation_id_owned.as_str();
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
        mirror_permission(tx, conversation_id, Some(profile))?;
        Ok(profile)
    })
}

/// Hydrate durable control plane state for `conversation_id` from SQLite KV + event log.
pub fn load_conversation_control_state(
    store: &Store,
    conversation_id: &str,
) -> ConversationControlState {
    let conversation_id_owned = resolve_canonical_session_id(store, conversation_id);
    let conversation_id = conversation_id_owned.as_str();
    store.with_read_snapshot(|snapshot| read_control(snapshot, conversation_id))
        .unwrap_or_else(|_| ConversationControlState {
            permission_profile: PermissionProfile::Cautious.as_canonical_str().to_owned(),
            ..ConversationControlState::default()
        })
}

fn read_control(
    store: &nola_store::db::StoreSnapshot<'_>,
    conversation_id: &str,
) -> Result<ConversationControlState, nola_store::StoreError> {
    let draft_kv = store.get_kv(&session_draft_key(conversation_id))?.unwrap_or_default();
    let meta_kv = store.get_kv(&session_meta_key(conversation_id))?.unwrap_or_default();

    let draft_text = draft_kv.str_or(&["draft_text"], "").to_string();
    let draft_attachments = draft_kv
        .arr_any(&["draft_attachments"])
        .cloned()
        .unwrap_or_default();
    let model_override = draft_kv
        .str_non_empty(&["model_override"])
        .or_else(|| meta_kv.str_non_empty(&["selectedModelId", "selected_model_id"]))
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
        draft_kv
            .str_non_empty(&["reasoning_effort"])
            .or_else(|| meta_kv.str_non_empty(&["reasoningEffort", "reasoning_effort"])),
    );
    let persisted_cursor = draft_kv.u64_any(&["projection_cursor"]).unwrap_or(0);
    let projection = Store::conversation_projection_scope(conversation_id);
    let live_seq = store.latest_event_sequence(conversation_id)?
        .max(store.latest_event_sequence(&projection)?).max(0) as u64;
    let updated_at_ms = draft_kv.i64_any(&["updated_at_ms"]).unwrap_or(0);

    let permission_profile = match stored_permission(&|key| store.get_kv(key), conversation_id) {
        Ok(Some(profile)) => profile,
        Ok(None) => crate::web_api::permission_from_settings(store.get_kv("agent_settings")?),
        Err(_) => PermissionProfile::Cautious,
    }.as_canonical_str().to_owned();
    let plan_mode = decode_plan_mode(store.get_kv(&format!("plan_mode:{conversation_id}"))?);

    let active_toolset_ids = nola_engine::toolsets::conversation_toolset_ids(&draft_kv, &meta_kv);

    Ok(ConversationControlState {
        draft_text,
        draft_attachments,
        draft_experts: draft_kv["draft_experts"]
            .as_array()
            .cloned()
            .unwrap_or_default(),
        permission_profile,
        plan_mode,
        projection_cursor: persisted_cursor.max(live_seq),
        model_override,
        reasoning_effort,
        active_toolset_ids,
        updated_at_ms,
    })
}

/// The status badge is localized by each client. Do not duplicate the engine's
/// progress markers in the detail line or let them obscure a completed result.
pub(crate) fn task_detail(task: &Value, status: &str, limit: usize) -> Option<String> {
    let first = |keys: &[&str]| keys.iter().find_map(|key| task.str_non_empty(&[key]));
    let event = task.str_non_empty(&["last_event_summary"]).filter(|s| {
        !matches!(*s, "Starting" | "Thinking" | "Stopping…" | "Completed" | "Failed"
            | "Stopped" | "Timed out" | "Interrupted")
            && !s.starts_with("Running ")
    });
    let detail = match status.to_ascii_lowercase().as_str() {
        "completed" | "succeeded" => first(&["output_summary", "output", "summary"]),
        "failed" | "interrupted" => first(&["error", "output_summary", "summary"]),
        _ => None,
    };
    detail.or_else(|| first(&["current_step"])).or(event)
        .or_else(|| first(&["output_summary", "error", "output", "summary", "prompt_summary", "prompt"]))
        .map(|text| text.chars().take(limit).collect())
}

/// Load background subagent task summaries for `conversation_id` from SQLite `durable_task`
/// records matching `parent_session_id == conversation_id`, sorted with running tasks first
/// and then most-recent `updated_at_ms` descending.
pub fn load_conversation_background_tasks(
    store: &Store,
    conversation_id: &str,
) -> Vec<BackgroundTaskSummary> {
    let conversation_id_owned = resolve_canonical_session_id(store, conversation_id);
    let conversation_id = conversation_id_owned.as_str();
    if store.get_session(conversation_id).ok().flatten().is_none() {
        return Vec::new();
    }
    let Ok(records) = store.list_module_records_matching::<Value>(
        "durable_task",
        "$.parent_session_id",
        &[conversation_id],
    ) else {
        return Vec::new();
    };
    let mut tasks = Vec::new();
    for rec in records {
        let parent = rec.str_or(&["parent_session_id"], "");
        if parent != conversation_id {
            continue;
        }
        let Some(id) = rec
            .str_non_empty(&["task_id", "id"])
            .map(ToString::to_string)
        else {
            continue;
        };
        let role = rec
            .str_non_empty(&["role"])
            .unwrap_or("subagent")
            .to_string();
        let title = rec
            .str_non_empty(&["role", "title"])
            .map(ToString::to_string)
            .unwrap_or_else(|| id.clone());
        let status = rec
            .str_or(&["status"], "running")
            .trim()
            .to_ascii_lowercase();
        let summary = task_detail(&rec, &status, 240);
        let active_tool = rec.str_non_empty(&["active_tool"]).map(ToString::to_string);
        let steps = rec.u64_any(&["steps"]).unwrap_or(0) as u32;
        let parent_task_id = rec
            .str_non_empty(&["parent_task_id"])
            .map(ToString::to_string);
        let child_session_id = rec
            .str_non_empty(&["session_id", "child_session_id"])
            .map(ToString::to_string);
        let worktree_path = rec
            .str_non_empty(&["worktree_path"])
            .map(ToString::to_string);
        let branch = rec.str_non_empty(&["branch"]).map(ToString::to_string);
        let execution_backend = rec
            .get("execution_backend")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let resolved_model = rec
            .get("resolved_model")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                rec.get("model")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .map(ToString::to_string);
        let reasoning_effort = rec
            .get("reasoning_effort")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let updated_at_ms = rec
            .i64_any(&["updated_at_ms", "ended_at_ms", "started_at_ms"])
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
            execution_backend,
            resolved_model,
            reasoning_effort,
            updated_at_ms,
        });
    }
    tasks.extend(crate::verify_runtime::background_tasks(store, conversation_id));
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
    let conversation_id_owned = resolve_canonical_session_id(store, conversation_id);
    let conversation_id = conversation_id_owned.as_str();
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
    patch_control_with_commit(store, runtime, conversation_id, patch, |_| Ok(()))
}

/// Native transports persist the request receipt in the same SQLite transaction.
/// HTTP control updates use the same validation and write path without an envelope.
pub(crate) fn patch_control_with_commit(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
    patch: &Value,
    commit: impl FnOnce(&nola_store::StoreTx<'_>) -> Result<(), nola_store::StoreError>,
) -> Result<ConversationSnapshot, (&'static str, String)> {
    let conversation_id_owned = resolve_canonical_session_id(store, conversation_id);
    let conversation_id = conversation_id_owned.as_str();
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
    let selection = field("active_toolset_ids", "activeToolsetIds")
        .map(|value| {
            let invalid = || ("invalid_toolset", "invalid_toolset_selection".to_owned());
            let mut ids = Vec::new();
            for item in value.as_array().ok_or_else(invalid)? {
                let id = item
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(invalid)?;
                if !ids.iter().any(|existing| existing == id) {
                    ids.push(id.to_owned());
                }
            }
            if !ids.is_empty() {
                let sets =
                    nola_modules::custom_tools::list_toolsets(store).map_err(|_| invalid())?;
                if ids
                    .iter()
                    .any(|id| !sets.iter().any(|s| s.enabled && s.id == *id))
                {
                    return Err(invalid());
                }
            }
            Ok(ids)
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
            if let Some(ids) = &selection {
                draft["active_toolset_ids"] = json!(ids);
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
                    mirror_permission(tx, conversation_id, Some(profile))?;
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
            if patch != &json!({}) {
                draft["updated_at_ms"] = json!(now_ms());
                tx.set_kv(&draft_key, &draft)?;
            }
            if let Some(enabled) = field("plan_mode", "planMode").and_then(Value::as_bool) {
                tx.set_kv(&format!("plan_mode:{conversation_id}"), &json!(enabled))?;
            }
            if let Some(next_model_id) = patched_model_override {
                tx.update_session_model(conversation_id, next_model_id.as_deref())?;
            }
            commit(tx)?;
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
    runtime.set_control_state(conversation_id, state.clone());
    if permission == Some(PermissionProfile::AllowAll) {
        runtime.interactions().approve_all_pending(conversation_id);
    }
    let mut snapshot = runtime.snapshot_with_control(conversation_id, state);
    drop(_guard);
    snapshot.background_tasks = load_conversation_background_tasks(store, conversation_id);
    Ok(snapshot)
}

type ControlError = (&'static str, String);

/// Adapter for the configuration and session HTTP routes and native setters.
/// The revision check runs on the same SQLite transaction as the control patch.
/// A failed precondition rolls back the entire patch before runtime publication.
pub(crate) fn configure_session(
    store: &Store,
    runtime: &ConversationRuntime,
    id: &str,
    body: &Value,
    create: Option<nola_types::Session>,
) -> Result<(nola_types::Session, i64), ControlError> {
    configure_with_settings(store, runtime, id, body, create, None, None)
}

pub(crate) struct TitleEdit<'a> {
    pub source: &'a str,
    pub owner: Option<&'a str>,
    pub expected: Option<u64>,
    pub updated_at_ms: Option<i64>,
    pub receipt: Option<(String, u64)>,
}

pub(crate) fn configure_with_settings(
    store: &Store,
    runtime: &ConversationRuntime,
    id: &str,
    body: &Value,
    create: Option<nola_types::Session>,
    native: Option<&mut dyn FnMut(&mut serde_json::Map<String, Value>)>,
    mut rename: Option<&mut TitleEdit<'_>>,
) -> Result<(nola_types::Session, i64), ControlError> {
    let resolved_id = if create.is_none() {
        resolve_canonical_session_id(store, id)
    } else {
        id.to_owned()
    };
    let id = resolved_id.as_str();
    let is_native = native.is_some();
    let clear = is_native && body.get("permissionProfile").is_some_and(Value::is_null);
    let mut patch = json!({});
    for (source, target) in [
        ("selectedModelId", "model_override"),
        ("reasoningEffort", "reasoning_effort"),
        ("permissionProfile", "permission_profile"),
        ("permission_profile", "permission_profile"),
    ] {
        if let Some(value) = body.get(source) {
            if target != "permission_profile" && !value.is_string() && !value.is_null() {
                return Err(("invalid_argument", format!("invalid {source}")));
            }
            if target != "permission_profile" || !clear {
                patch[target] = value.clone();
            }
        }
    }
    if native.is_some() {
        if let Some(mode) = body["planMode"].as_bool() {
            patch["plan_mode"] = json!(mode);
        }
    }
    let mut result = None;
    let mut failure = None;
    let outcome = patch_control_with_commit(store, runtime, id, &patch, |tx| {
        let mut abort = |code: &'static str, message: String| {
            failure = Some((code, message));
            nola_store::StoreError::Other(code.into())
        };
        let creating = create.is_some();
        let mut session = match (tx.get_session(id)?, create) {
            (Some(session), None) => session,
            (None, Some(session)) if session.id == id => session,
            (None, _) => return Err(abort("conversation_not_found", id.to_owned())),
            (Some(_), Some(_)) => return Err(abort("conversation_exists", id.to_owned())),
        };
        let key = session_meta_key(id);
        let mut meta = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
        if !meta.is_object() {
            return Err(nola_store::StoreError::Other(
                "invalid conversation metadata".into(),
            ));
        }
        let expected = body.i64_any(&["expectedRevision", "expected_revision"]);
        let current = if creating {
            0
        } else {
            meta.i64_any(&["configurationRevision", "configuration_revision"])
                .unwrap_or(1)
                .max(1)
        };
        if let Some(expected) = expected.filter(|v| *v != current) {
            return Err(abort("revision_conflict",json!({"status":"conflict","conversation_id":id,"expected_revision":expected,"actual_revision":current}).to_string()));
        }
        if let Some(update) = native {
            if clear {
                if let Some(fields) = meta.as_object_mut() {
                    fields.remove("permissionProfile");
                    fields.remove("permission_profile");
                }
                mirror_permission(tx, id, None)?;
            }
            if let Some(root) = body.get("workspace_root").and_then(Value::as_str) {
                session.workspace_root = root.trim().to_owned();
            }
            let key = format!("conv_settings:{id}");
            let mut settings = read_settings(tx, &key)?;
            update(settings.as_object_mut().ok_or_else(|| {
                nola_store::StoreError::Other("invalid conversation settings".into())
            })?);
            tx.set_kv(&key, &json!(settings.to_string()))?;
        }
        if body.get("title").is_some_and(Value::is_string) || rename.is_some() {
            let mut title = body.str_any(&["title"]).map(str::to_owned);
            let revision = meta["revision"].as_u64().unwrap_or(1).max(1);
            if let Some(expected) = rename.as_ref().and_then(|edit| edit.expected) {
                if expected != revision {
                    return Err(abort(
                        "revision_conflict",
                        json!({
                            "scope_id": format!("conversation:{id}"),
                            "expected_revision": expected, "actual_revision": revision
                        })
                        .to_string(),
                    ));
                }
            }
            let next = revision
                .checked_add(1)
                .ok_or_else(|| nola_store::StoreError::Other("title revision overflow".into()))?;
            if !creating {
                let key = format!("conv_settings:{id}");
                let mut settings = read_settings(tx, &key)?;
                let fields = settings.as_object_mut().ok_or_else(|| {
                    nola_store::StoreError::Other("invalid conversation settings".into())
                })?;
                let source = rename.as_ref().map_or("manual", |edit| edit.source);
                let mut owner = rename.as_ref().and_then(|edit| edit.owner).map(str::to_owned);
                if source == "first_message" {
                    let origin = fields.str_any(&["titleSource"]);
                    if title.is_none() {
                        let eligible = origin == Some("automatic")
                            || (matches!(origin, None | Some("first_message")) && session.title.trim().is_empty());
                        let first = if eligible { tx.first_user_value(id, first_title)? } else { None };
                        let Some((text, message_id)) = first else {
                            result = Some((session, current));
                            return Ok(());
                        };
                        title = Some(text);
                        owner = Some(message_id);
                    } else if matches!(origin, Some("user" | "manual")) {
                        return Err(abort("conflict", "cannot overwrite manual conversation title with first_message".into()));
                    }
                }
                fields.insert("titleSource".into(), json!(source));
                if let Some(owner) = owner {
                    fields.insert("titleOwnerMessageId".into(), json!(owner));
                } else if matches!(source, "user" | "manual") {
                    fields.remove("titleOwnerMessageId");
                }
                let raw = settings.to_string();
                tx.set_kv(&key, &json!(raw))?;
                if let Some(edit) = rename.as_mut() {
                    edit.receipt = Some((raw, next));
                }
            }
            session.title = title.ok_or_else(|| abort("invalid_argument", "missing title".into()))?;
            meta["revision"] = json!(next);
        }
        let pinned = body.bool_any(&["isPinned"]);
        if let Some(pin) = pinned {
            meta["isPinned"] = json!(pin);
        }
        if let Some(backend) = body.get("executionBackend").or_else(|| body.get("execution_backend")) {
            let backend = parse_execution_backend(backend)
                .ok_or_else(|| abort("invalid_argument", "invalid execution_backend".into()))?;
            meta["executionBackend"] = json!(backend);
            if let Some(fields) = meta.as_object_mut() { fields.remove("execution_backend"); }
        }
        if let Some(source) = body.str_any(&["selectedModelSource"]) {
            session.model_connection = (!source.is_empty()).then(|| source.to_owned());
        }
        if let Some(model) = patch.get("model_override") {
            session.model_id = model
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
        }
        if let Some(selection) = body.get("modelSelectionId") {
            meta["modelSelectionId"] = selection.clone();
        }
        if let Some(knowledge) = body
            .get("knowledge")
            .filter(|x| x.is_string() || x.is_object())
        {
            let k = crate::web_api::conversation_knowledge_key(id);
            let mut record = tx.get_kv(&k)?.unwrap_or_else(|| json!({}));
            if !record.is_object() {
                return Err(nola_store::StoreError::Other(
                    "invalid conversation knowledge".into(),
                ));
            }
            if let Some(text) = knowledge
                .as_str()
                .or_else(|| knowledge["keyPointsMarkdown"].as_str())
            {
                record["keyPointsMarkdown"] = json!(text);
                record["summary"] = json!(text);
            }
            for field in ["wikiMarkdown", "summary"] {
                if knowledge[field].is_string() {
                    record[field] = knowledge[field].clone();
                }
            }
            if knowledge["entries"].is_array() {
                record["entries"] = knowledge["entries"].clone();
            }
            record["updatedAt"] = json!(now_ms());
            tx.set_kv(&k, &record)?;
        }
        let settings_changed = is_native && body["pinOnly"] != true
            || patch != json!({})
            || body.get("executionBackend").is_some() || body.get("execution_backend").is_some()
            || body.get("selectedModelSource").is_some()
            || body.get("knowledge").is_some();
        let revision =
            if creating || settings_changed || pinned.is_some() || body.get("title").is_none() {
                current.checked_add(1).ok_or_else(|| {
                    nola_store::StoreError::Other("configuration revision overflow".into())
                })?
            } else {
                current
            };
        meta["configurationRevision"] = json!(revision);
        tx.set_kv(&key, &meta)?;
        if creating || settings_changed || body.get("title").is_some() {
            session.updated_at_ms = rename
                .as_ref()
                .and_then(|edit| edit.updated_at_ms)
                .unwrap_or_else(now_ms);
            tx.upsert_session(&session)?;
        }
        result = Some((session, revision));
        Ok(())
    });
    if let Some(err) = failure {
        return Err(err);
    }
    outcome?;
    result.ok_or(("storage_error", "missing session".into()))
}

fn mirror_permission(
    tx: &nola_store::StoreTx<'_>,
    id: &str,
    profile: Option<PermissionProfile>,
) -> Result<(), nola_store::StoreError> {
    let key = format!("conv_perm:{id}");
    if tx.get_kv(&key)?.is_some() {
        tx.set_kv(&key, &json!(profile.map(|p| p.as_str())))?;
    }
    let key = format!("conv_settings:{id}");
    let mut settings = read_settings(tx, &key)?;
    let fields = settings
        .as_object_mut()
        .ok_or_else(|| nola_store::StoreError::Other("invalid conversation settings".into()))?;
    fields.remove("permission_profile");
    for name in ["permissionProfile", "permissionModeRawValue"] {
        if let Some(p) = profile {
            fields.insert(name.into(), json!(p.as_str()));
        } else {
            fields.remove(name);
        }
    }
    tx.set_kv(&key, &json!(settings.to_string()))
}

pub(crate) fn stored_permission(
    get: &dyn Fn(&str) -> Result<Option<Value>, nola_store::StoreError>,
    id: &str,
) -> Result<Option<PermissionProfile>, nola_store::StoreError> {
    let parse = |value: &Value| {
        PermissionProfile::parse_strict(value.as_str().unwrap_or(""))
            .map(Some)
            .map_err(nola_store::StoreError::Other)
    };
    let meta = get(&session_meta_key(id))?.unwrap_or(Value::Null);
    if let Some(value) = meta
        .get("permissionProfile")
        .or_else(|| meta.get("permission_profile"))
        .filter(|v| !v.is_null())
    {
        return parse(value);
    }
    if let Some(value) = get(&format!("conv_perm:{id}"))?.filter(|v| !v.is_null()) {
        return parse(&value);
    }
    let settings = match get(&format!("conv_settings:{id}"))? {
        Some(Value::String(raw)) if !raw.trim().is_empty() => serde_json::from_str(&raw)?,
        Some(value) => value,
        None => return Ok(None),
    };
    for field in [
        "permissionModeRawValue",
        "permissionProfile",
        "permission_profile",
    ] {
        if let Some(value) = settings
            .get(field)
            .filter(|v| !v.is_null() && v.as_str() != Some(""))
        {
            return parse(value);
        }
    }
    Ok(None)
}

// Serialize publishing committed control changes into a shared in-process runtime with deletion.
static CONTROL_COMMITS: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub(crate) fn conversation_commit_guard() -> std::sync::MutexGuard<'static, ()> {
    CONTROL_COMMITS
        .lock()
        .unwrap_or_else(|err| err.into_inner())
}

pub fn delete_conversation_control_state(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
) -> Result<(), nola_store::StoreError> {
    let _guard = conversation_commit_guard();
    for key in session_id_variants(conversation_id) {
        for owner in store.delete_session_tree(&key)? {
            runtime.delete_conversation(&owner);
        }
    }
    Ok(())
}

pub(crate) fn change_plan(
    store: &Store,
    id: &str,
    change: nola_engine::planning::PlanChange<'_>,
) -> Result<Value, (&'static str, String)> {
    let _guard = conversation_commit_guard();
    let id_owned = resolve_canonical_session_id(store, id);
    let id = id_owned.as_str();
    let plan = nola_engine::planning::commit_session_plan(store, id, change)?;
    crate::shared_conversation_runtime()
        .set_control_state(id, load_conversation_control_state(store, id));
    Ok(plan)
}
