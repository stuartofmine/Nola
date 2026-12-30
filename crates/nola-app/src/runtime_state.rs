// SPDX-License-Identifier: AGPL-3.0-only
//! Authoritative Rust persistence & hydration bridge for `ConversationControlState`
//! (per-conversation drafts, permission profile, plan mode, projection cursor, and model overrides).
//!
//! All platforms (Web, macOS, iOS, Android, CLI/TUI) read and patch conversation control state
//! through this module so no client needs to maintain divergent local draft/mode state machines.

pub(crate) mod queue;

use crate::json_args::JsonValueExt;
use nola_engine::{
    planning::decode_plan_mode, BackgroundTaskSummary, ConversationControlState, ConversationRuntime,
    ConversationSnapshot,
};
use nola_engine::conversation_title::{first_title, read_settings};
use nola_store::Store;
use nola_types::{now_ms, presentation::ConversationShelf, PermissionProfile};
use serde_json::{json, Value};

use crate::tui::i18n::TuiLocale;
use crate::web_api::session_meta_key;

/// Native UUID casing varies. Inspect each distinct candidate once within
/// the same WAL snapshot, including the Bot binding used to resolve shadows.
pub(crate) fn get_session_case_insensitive(
    store: &Store, id: &str,
) -> Result<Option<nola_types::Session>, nola_store::StoreError> {
    store.with_read_snapshot(|view| session_in_snapshot(view, id))
}

pub(crate) fn session_in_snapshot(
    view: &nola_store::db::StoreSnapshot<'_>, id: &str,
) -> Result<Option<nola_types::Session>, nola_store::StoreError> {
    let mut candidates = view.session_candidates(id)?;
    if candidates.len() > 1 {
        for i in 0..candidates.len() {
            if crate::bot_conversation::binding_id(&|k| view.get_kv(k), &candidates[i].id)?.is_some() {
                return Ok(Some(candidates.swap_remove(i)));
            }
        }
        candidates.sort_by_key(|s| std::cmp::Reverse(s.updated_at_ms));
    }
    Ok(candidates.into_iter().next())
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
        if tx.conversation_deleted(conversation_id)? {
            return Err(nola_store::StoreError::Other("conversation_deleted".into()));
        }
        let meta_now = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
        let explicit_perm = meta_now.bool_any(&["permissionProfileExplicit", "permission_profile_explicit"]).unwrap_or(false);
        if let Some(bot_id) = crate::bot_conversation::binding_id(&|k| tx.get_kv(k), conversation_id)? {
            if !explicit_perm {
                if let Some(bot) = tx.get_module_record::<nola_modules::bots::BotRecord>(nola_modules::bots::KIND_BOT, &bot_id)? {
                    if let Some(raw) = bot.permission_profile.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        if let Ok(profile) = PermissionProfile::parse_strict(raw) {
                            return Ok(profile);
                        }
                    }
                    // Live Bot inherits global/initial without freezing an explicit override.
                    return Ok(initial);
                }
            }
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

/// Both spellings are published. Accept equal aliases and reject ambiguity.
pub(crate) fn request_permission_profile(request: &Value) -> Result<Option<PermissionProfile>, String> {
    let mut profile = None;
    for key in ["permission_profile", "permissionProfile"] {
        if let Some(raw) = request.get(key) {
            let value = PermissionProfile::parse_strict(raw.as_str().ok_or("permission profile must be a string")?)?;
            if profile.is_some_and(|previous| previous != value) {
                return Err("conflicting permission profiles".into());
            }
            profile = Some(value);
        }
    }
    Ok(profile)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RevisionOwner {
    Control,
    // configure_with_settings checks the previous revision and advances it
    // once for the entire edit, in the same transaction.
    Configuration,
}

fn write_explicit_permission(
    tx: &nola_store::StoreTx<'_>, conversation_id: &str, meta: &mut Value,
    profile: PermissionProfile, owner: RevisionOwner,
) -> Result<(), nola_store::StoreError> {
    // A change via HTTP/FFI or a CLI override must invalidate stale settings
    // windows just as a revision-checked configuration edit would.
    let changed = meta.str_any(&["permissionProfile", "permission_profile"]) != Some(profile.as_str());
    let current = meta.i64_any(&["configurationRevision", "configuration_revision"]).unwrap_or(1).max(1);
    let fields = meta.as_object_mut()
        .ok_or_else(|| nola_store::StoreError::Other("invalid conversation metadata".into()))?;
    if changed && owner == RevisionOwner::Control {
        let next = current.checked_add(1)
            .ok_or_else(|| nola_store::StoreError::Other("configuration revision overflow".into()))?;
        fields.insert("configurationRevision".into(), json!(next));
    }
    fields.insert("permissionProfile".into(), json!(profile.as_str()));
    fields.insert("permissionProfileExplicit".into(), json!(true));
    fields.remove("permission_profile");
    mirror_permission(tx, conversation_id, Some(profile))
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
        if tx.conversation_deleted(conversation_id)? {
            return Err(nola_store::StoreError::Other("conversation_deleted".into()));
        }
        let mut meta = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
        write_explicit_permission(tx, conversation_id, &mut meta, profile, RevisionOwner::Control)?;
        tx.set_kv(&key, &meta)?;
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

pub(crate) fn read_control(
    store: &nola_store::db::StoreSnapshot<'_>,
    conversation_id: &str,
) -> Result<ConversationControlState, nola_store::StoreError> {
    let draft_kv = store.get_kv(&session_draft_key(conversation_id))?.unwrap_or_default();
    let meta_kv = store.get_kv(&session_meta_key(conversation_id))?.unwrap_or_default();
    let live_bot = crate::bot_conversation::binding_id(&|k| store.get_kv(k), conversation_id)?
        .and_then(|bot_id| store.get_module_record::<nola_modules::bots::BotRecord>(nola_modules::bots::KIND_BOT, &bot_id).ok().flatten());
    let has_bot = live_bot.is_some();
    let explicit_model = meta_kv.bool_any(&["modelExplicit", "model_explicit"]).unwrap_or(false);
    let explicit_effort = meta_kv.bool_any(&["reasoningEffortExplicit", "reasoning_effort_explicit"]).unwrap_or(false);
    let explicit_perm = meta_kv.bool_any(&["permissionProfileExplicit", "permission_profile_explicit"]).unwrap_or(false);

    let draft_text = draft_kv.str_or(&["draft_text"], "").to_string();
    let draft_attachments = draft_kv
        .arr_any(&["draft_attachments"])
        .cloned()
        .unwrap_or_default();
    let model_override = if has_bot && !explicit_model {
        live_bot.as_ref().and_then(|b| b.model_override.as_deref())
            .map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)
    } else {
        draft_kv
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
            })
            .or_else(|| live_bot.as_ref().and_then(|b| b.model_override.as_deref())
                .map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string))
    };
    let reasoning_effort = if has_bot && !explicit_effort {
        normalize_reasoning_effort(live_bot.as_ref().and_then(|b| b.reasoning_effort.as_deref()))
    } else {
        normalize_reasoning_effort(
            draft_kv
                .str_non_empty(&["reasoning_effort"])
                .or_else(|| meta_kv.str_non_empty(&["reasoningEffort", "reasoning_effort"]))
                .or_else(|| live_bot.as_ref().and_then(|b| b.reasoning_effort.as_deref())),
        )
    };
    let persisted_cursor = draft_kv.u64_any(&["projection_cursor"]).unwrap_or(0);
    let projection = Store::conversation_projection_scope(conversation_id);
    let raw_seq = store.latest_event_sequence(conversation_id)?.max(0) as u64;
    let proj_seq = store.latest_event_sequence(&projection)?.max(0) as u64;
    let live_seq = raw_seq.saturating_add(proj_seq);
    let updated_at_ms = draft_kv.i64_any(&["updated_at_ms"]).unwrap_or(0);

    let permission_profile = if has_bot && !explicit_perm {
        live_bot.as_ref().and_then(|b| b.permission_profile.as_deref())
            .map(str::trim).filter(|s| !s.is_empty())
            .and_then(|raw| PermissionProfile::parse_strict(raw).ok())
            .unwrap_or_else(|| crate::web_api::permission_from_settings(store.get_kv("agent_settings").ok().flatten()))
    } else {
        match stored_permission(&|key| store.get_kv(key), conversation_id) {
            Ok(Some(profile)) => profile,
            Ok(None) => crate::web_api::permission_from_settings(store.get_kv("agent_settings")?),
            Err(_) => PermissionProfile::Cautious,
        }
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

/// Durable rows are newest first. The same identity may have an older
/// subagent entry and a newer runtime entry; a completed task must not
/// become active just because an old snapshot happened to be running.
fn conversation_task_records(
    view: &nola_store::db::StoreSnapshot<'_>,
    owner: &str,
) -> Result<Vec<(Value, i64)>, nola_store::StoreError> {
    let mut rows = view.task_records(&["runtime_task", "subagent_task", "durable_task"], &[owner])?;
    let mut seen = std::collections::HashSet::with_capacity(rows.len());
    rows.retain(|(row, _)| row.str_non_empty(&["task_id", "id"]).is_some_and(|id| seen.insert(id.to_owned())));
    Ok(rows)
}

fn collaboration_summaries(
    view: &nola_store::db::StoreSnapshot<'_>,
    owner: &str,
    locale: Option<TuiLocale>,
) -> Result<Vec<BackgroundTaskSummary>, nola_store::StoreError> {
    let mut tasks = crate::verify_runtime::background_tasks(view, owner)?;
    tasks.extend(crate::orchestrator::background_task_summaries(view, owner, locale)?);
    Ok(tasks)
}

fn task_state(task: &Value) -> String {
    let value = task.str_non_empty(&["status", "state"]).unwrap_or("queued");
    value.trim().to_ascii_lowercase()
}

fn task_is_terminal(status: &str) -> bool {
    matches!(status, "completed" | "succeeded" | "done" | "failed" | "interrupted" | "cancelled"
        | "timed_out" | "canceled" | "stopped" | "sealed")
}

/// Load the latest background summaries for one session, running first.
pub fn load_conversation_background_tasks(
    store: &Store,
    conversation_id: &str,
) -> Vec<BackgroundTaskSummary> {
    try_load_conversation_background_tasks(store, conversation_id, None).unwrap_or_default()
}

pub(crate) fn try_load_conversation_background_tasks(
    store: &Store, conversation_id: &str, locale: Option<TuiLocale>,
) -> Result<Vec<BackgroundTaskSummary>, nola_store::StoreError> {
    store.with_read_snapshot(|view| {
        let Some(owner) = session_in_snapshot(view, conversation_id)? else { return Ok(Vec::new()); };
        background_tasks_in_snapshot(view, &owner.id, locale)
    })
}

/// Compact inspector read for native and paired clients. The whole result
/// comes from one WAL snapshot and the wire id retains the caller's casing.
pub(crate) fn inspector_projection(
    store: &Store, wire_id: &str, include_tasks: bool, locale: Option<TuiLocale>,
) -> Result<Value, nola_store::StoreError> {
    store.with_read_snapshot(|view| {
        let session = session_in_snapshot(view, wire_id)?;
        let owner = session.as_ref().map_or(wire_id, |s| s.id.as_str());
        let checklist = nola_engine::planning::session_todos_snapshot(view, owner)?;
        let goals = crate::conversation_goals::snapshot(view, owner)?;
        let mut result = json!({
            "conversation_id":wire_id,
            "goal_projection":goals.projection,
            "plan":checklist.progress(wire_id),
        });
        if include_tasks {
            result["task_projection"] = task_projection_in_snapshot(view, wire_id, owner, locale)?;
        }
        Ok(result)
    })
}

// All task surfaces use the same compact, optional worker receipt. The
// pre-existing task kind is kept for older v2 clients.
fn project_worker_receipt(row: &mut Value, task: &BackgroundTaskSummary) {
    if let Some(assignment) = &task.assignment {
        row["assignment"] = json!(assignment);
    }
    if let Some(node) = &task.claimed_by_node_id {
        row["claimed_by_node_id"] = json!(node);
    }
    if let Some(source) = &task.model_source {
        row["model_source"] = json!(source);
    }
    if let Some(number) = task.verify_check_number {
        row["verify_check_number"] = json!(number);
    }
    if task.waiting_for_coordinator {
        row["waiting_for_coordinator"] = json!(true);
    }
    if let Some(view) = &task.view {
        row["view"] = view.clone();
    }
}

pub(crate) fn task_projection_in_snapshot(
    view: &nola_store::db::StoreSnapshot<'_>, conv_id: &str, core_session_id: &str, locale: Option<TuiLocale>,
) -> Result<Value, nola_store::StoreError> {
    let saved = view.get_kv(&format!("session_projection:{core_session_id}"))?;
    let mut projection = project_tasks(view, conv_id, core_session_id, saved.as_ref())?;
    // Inspection includes verification and orchestration reports. These are
    // display rows only. Never manufacture an actionable parent-turn ID.
    for item in collaboration_summaries(view, core_session_id, locale)? {
        if projection["tasks"].get(&item.id).is_some() { continue; }
        let revision = projection["revision"].as_i64().unwrap_or(0).max(item.updated_at_ms);
        projection["revision"] = json!(revision);
        if let Some(order) = projection["order"].as_array_mut() { order.push(json!(item.id)); }
        projection["tasks"][&item.id] = json!({
            "id":item.id, "owner_session_id":conv_id, "kind":"agent", "state":item.status, "display_only":true,
            "title":item.title, "expert_name":item.role, "current_step":item.summary,
            "active_tool":item.active_tool.as_ref().filter(|_| !task_is_terminal(&item.status)),
            "steps":item.steps, "worktree_path":item.worktree_path, "branch":item.branch,
            "execution_backend":item.execution_backend, "resolved_model":item.resolved_model,
            "reasoning_effort":item.reasoning_effort,
            "lineage":{"parent_task_id":item.parent_task_id,"child_session_id":item.child_session_id}
        });
        project_worker_receipt(&mut projection["tasks"][&item.id], &item);
    }
    Ok(projection)
}

pub(crate) fn project_tasks(
    view: &nola_store::db::StoreSnapshot<'_>, conv_id: &str, core_session_id: &str, saved: Option<&Value>,
) -> Result<Value, nola_store::StoreError> {
    let mut raw_tasks = conversation_task_records(view, core_session_id)?;
    let revision = raw_tasks.first().map_or(0, |(_, at)| (*at).max(0));
    raw_tasks.sort_by(|(a, _), (b, _)| {
        let created = |v: &Value| v.i64_any(&["created_at_ms", "started_at_ms"]).unwrap_or(0);
        created(a).cmp(&created(b)).then_with(|| a.str_any(&["task_id", "id"]).cmp(&b.str_any(&["task_id", "id"])))
    });
    // Keep projection-only tasks and guidance from v2 snapshots, but let
    // newer durable task rows replace stale state, progress and tool badges.
    let previous = saved.and_then(|p| p.get("task_projection"));
    let mut proj_tasks = previous.and_then(|p| p["tasks"].as_object()).cloned().unwrap_or_default();
    proj_tasks.retain(|id, task| {
        if task["id"] != id.as_str() || !task.str_non_empty(&["owner_session_id"]).is_some_and(|owner|
            nola_types::same_session_id(owner, conv_id) || nola_types::same_session_id(owner, core_session_id)) {
            return false;
        }
        task["owner_session_id"] = json!(conv_id);
        true
    });
    let mut ordered = std::collections::HashSet::new();
    let mut proj_order: Vec<Value> = previous.and_then(|p| p["order"].as_array()).into_iter().flatten()
        .filter_map(Value::as_str).filter(|id| proj_tasks.contains_key(*id) && ordered.insert(id.to_string()))
        .map(|id| json!(id)).collect();
    let revision = revision.max(previous.and_then(|p| p["revision"].as_i64()).unwrap_or(0));
    for (task, _) in raw_tasks {
        let tid = task.str_non_empty(&["task_id", "id"]).unwrap_or_default().to_string();
        let state_str = task_state(&task);
        let prior = proj_tasks.get(&tid);
        let prior_field = |key: &str| prior.and_then(|item| item.get(key));
        let title_str = task.str_non_empty(&["title", "expert_name", "role"])
            .or_else(|| prior_field("title").and_then(Value::as_str)).unwrap_or_default();
        let current_step = task_detail(&task, &state_str, 180);
        let lineage = prior_field("lineage");
        let parent_task_id = task.get("parent_task_id").or_else(|| task.pointer("/lineage/parent_task_id"))
            .or_else(|| lineage.and_then(|v| v.get("parent_task_id")));
        let child_session_id = task.get("child_session_id").or_else(|| task.pointer("/lineage/child_session_id"))
            .or_else(|| lineage.and_then(|v| v.get("child_session_id"))).or_else(|| task.get("session_id"));
        let turn = task.str_non_empty(&["owner_turn_id", "parent_run_id"])
            .or_else(|| prior_field("owner_turn_id").and_then(Value::as_str)).unwrap_or_default();
        let handle = json!({
            "id": tid, "owner_session_id": conv_id,
            "owner_turn_id": turn,
            "kind": task.str_non_empty(&["kind"]).or_else(|| prior_field("kind").and_then(Value::as_str)).unwrap_or("agent"),
            "state": state_str, "title": title_str,
            "expert_id": task.get("expert_id").cloned().unwrap_or(Value::Null),
            "expert_name": task.get("expert_name").or_else(|| task.get("role")).cloned().unwrap_or(Value::Null),
            "execution_backend": task.get("execution_backend").cloned().unwrap_or(Value::Null),
            "resolved_model": task.get("resolved_model").or_else(|| task.get("model")).cloned().unwrap_or(Value::Null),
            "reasoning_effort": task.get("reasoning_effort").cloned().unwrap_or(Value::Null),
            "progress": task.get("progress").filter(|value| value.is_number()).cloned().unwrap_or(Value::Null), "current_step": current_step,
            "active_tool": task.get("active_tool").filter(|_| !task_is_terminal(&state_str)),
            "steps": task.u64_any(&["steps"]).or_else(|| prior_field("steps").and_then(Value::as_u64)).unwrap_or(0),
            "worktree_path": task.get("worktree_path").cloned().unwrap_or(Value::Null),
            "branch": task.get("branch").cloned().unwrap_or(Value::Null),
            "cancel_requested": task.bool_any(&["cancel_requested"]).unwrap_or(false), "lineage": { "parent_task_id": parent_task_id,
            "child_session_id": child_session_id }
        });
        if ordered.insert(tid.clone()) { proj_order.push(json!(tid)); }
        if let Some(existing) = proj_tasks.get_mut(&tid).and_then(Value::as_object_mut) {
            for (key, value) in handle.as_object().into_iter().flatten() {
                if !value.is_null() || matches!(key.as_str(), "progress" | "active_tool" | "current_step")
                    || !existing.contains_key(key) {
                    existing.insert(key.clone(), value.clone());
                }
            }
        } else {
            proj_tasks.insert(tid, handle);
        }
    }
    for id in proj_tasks.keys() {
        if !ordered.contains(id) { proj_order.push(json!(id)); }
    }
    let mut guidance = previous.and_then(|p| p["guidance"].as_object()).cloned().unwrap_or_default();
    guidance.retain(|id, queue| {
        let Some(task) = proj_tasks.get(id) else { return false };
        let turn = task.str_non_empty(&["owner_turn_id"]);
        queue["pending"].as_array().into_iter().flatten().all(|message| {
            message.str_non_empty(&["parent_session_id"]).is_none_or(|session|
                nola_types::same_session_id(session, conv_id) || nola_types::same_session_id(session, core_session_id))
                && turn.is_none_or(|turn| message["parent_turn_id"] == turn)
        })
    });
    Ok(json!({
        "revision": revision, "tasks": proj_tasks, "guidance": guidance, "order": proj_order
    }))
}

fn background_tasks_in_snapshot(
    view: &nola_store::db::StoreSnapshot<'_>, conversation_id: &str, locale: Option<TuiLocale>,
) -> Result<Vec<BackgroundTaskSummary>, nola_store::StoreError> {
    let records = conversation_task_records(view, conversation_id)?;
    let mut tasks = Vec::with_capacity(records.len());
    for (rec, stored_at) in records {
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
            .str_non_empty(&["title", "expert_name", "role"])
            .map(ToString::to_string)
            .unwrap_or_else(|| id.clone());
        let status = task_state(&rec);
        let summary = task_detail(&rec, &status, 240);
        let active_tool = rec.str_non_empty(&["active_tool"]).filter(|_| !task_is_terminal(&status))
            .map(ToString::to_string);
        let steps = rec.u64_any(&["steps"]).unwrap_or(0) as u32;
        let parent_task_id = rec
            .str_non_empty(&["parent_task_id"])
            .or_else(|| rec["lineage"].str_non_empty(&["parent_task_id"]))
            .map(ToString::to_string);
        let child_session_id = rec
            .str_non_empty(&["child_session_id"])
            .or_else(|| rec["lineage"].str_non_empty(&["child_session_id"]))
            .or_else(|| rec.str_non_empty(&["session_id"]))
            .filter(|id| !nola_types::same_session_id(id, conversation_id))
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
            .unwrap_or(stored_at);
        tasks.push(BackgroundTaskSummary {
            verify_check_number: None,
            assignment: None, claimed_by_node_id: None, model_source: None,
            waiting_for_coordinator: false,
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
            view: None,
        });
    }
    tasks.extend(collaboration_summaries(view, conversation_id, locale)?);
    tasks.sort_by(|a, b| {
        let a_running = a.status == "running";
        let b_running = b.status == "running";
        b_running
            .cmp(&a_running)
            .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
            .then_with(|| a.id.cmp(&b.id))
    });
    let mut identities = std::collections::HashSet::with_capacity(tasks.len());
    tasks.retain(|task| identities.insert((task.kind.clone(), task.id.clone())));
    Ok(tasks)
}

/// A read-only list includes checklists and background work. Actionable
/// task handles retain their separate v2 ownership and parent-run checks.
pub(crate) struct ConversationTaskList {
    pub cursor: i64,
    pub tasks: Vec<Value>,
    pub todos: Value,
}

/// Bind the event cursor, all worker sources and todos to one WAL snapshot.
/// A reconnect can send this complete projection without replaying the history.
pub(crate) fn conversation_task_list(
    store: &Store, conversation_id: &str, locale: Option<TuiLocale>,
) -> Result<ConversationTaskList, nola_store::StoreError> {
    let (cursor, background, todos) = store.with_read_snapshot(|view| {
        let session = session_in_snapshot(view, conversation_id)?;
        let owner = session.as_ref().map_or(conversation_id, |s| s.id.as_str());
        let cursor = view.latest_event_sequence(owner)?;
        let background = if session.is_some() { background_tasks_in_snapshot(view, owner, locale)? } else { Vec::new() };
        let todos = nola_engine::planning::session_todos_snapshot(view, owner)?.raw;
        Ok((cursor, background, todos))
    })?;
    let mut tasks: Vec<Value> = background.into_iter()
        .map(|task| {
            let mut row = json!({
                "id": task.id,
                "title": task.title,
                "role": task.role,
                "agent": task.role,
                "status": task.status,
                "summary": task.summary.as_deref().unwrap_or_default(),
                "current_step": task.summary,
                "kind": task.kind,
                "active_tool": task.active_tool,
                "steps": task.steps,
                "parent_task_id": task.parent_task_id,
                "child_session_id": task.child_session_id,
                "worktree_path": task.worktree_path,
                "branch": task.branch,
                "execution_backend": task.execution_backend,
                "resolved_model": task.resolved_model,
                "reasoning_effort": task.reasoning_effort,
                "updated_at_ms": task.updated_at_ms
            });
            project_worker_receipt(&mut row, &task);
            row
        })
        .collect();
    tasks.extend(nola_engine::planning::session_todo_items(&todos).into_iter().map(|todo| json!({
        "id": todo.id, "title": todo.title, "status": todo.status, "kind": "todo",
    })));
    Ok(ConversationTaskList { cursor, tasks, todos })
}

/// Produce a full `ConversationSnapshot` combining live in-memory execution state
/// (`live_turn`, `pending_interactions`, `phase`, `revision`), durable `ConversationControlState`,
/// and durable background subagent tasks (`background_tasks`).
pub(crate) fn hydrated_conversation_snapshot(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
    locale: Option<TuiLocale>,
) -> ConversationSnapshot {
    // Durable receipts retain their acknowledgement even if the database is
    // temporarily unreadable. Report the failed refresh in the projection.
    try_hydrated_conversation_snapshot(store, runtime, conversation_id, locale).unwrap_or_else(|_| {
        let mut snapshot = runtime.snapshot(conversation_id);
        snapshot.last_error = Some("storage_error".into());
        snapshot
    })
}

/// With a locale, work handed to other agents and requests to the person carry the texts that Core writes for them.
pub(crate) fn try_hydrated_conversation_snapshot(
    store: &Store, runtime: &ConversationRuntime, conversation_id: &str, locale: Option<TuiLocale>,
) -> Result<ConversationSnapshot, nola_store::StoreError> {
    // Resolve casing, the draft, queue, phone lease and background tasks on
    // one WAL snapshot. A handoff between reads must not mix two owners.
    let (owner, control, queued, handoff, tasks) = store.with_read_snapshot(|view| {
        let session = session_in_snapshot(view, conversation_id)?;
        let id = session.as_ref().map_or(conversation_id, |s| s.id.as_str());
        let control = read_control(view, id)?;
        let queued = queue::in_snapshot(view, id)?;
        let handoff = crate::continuity::status_in_snapshot(view, id)?;
        let tasks = if session.is_some() { background_tasks_in_snapshot(view, id, locale)? } else { Vec::new() };
        Ok((id.to_owned(), control, queued, handoff, tasks))
    })?;
    let mut snapshot = runtime.snapshot_with_control(&owner, control);
    snapshot.queued_messages = queued;
    snapshot.handoff = Some(handoff);
    snapshot.background_tasks = tasks;
    if let Some(locale) = locale { crate::approval_words::describe_waiting(&mut snapshot.pending_interactions, locale); }
    Ok(snapshot)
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
    patch_control_with_commit(store, runtime, conversation_id, patch, None, |_| Ok(()))
}

/// Native transports persist the request receipt in the same SQLite transaction.
/// HTTP control updates use the same validation and write path without an envelope.
pub(crate) fn patch_control_with_commit(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
    patch: &Value,
    locale: Option<crate::tui::i18n::TuiLocale>,
    commit: impl FnOnce(&nola_store::StoreTx<'_>) -> Result<(), nola_store::StoreError>,
) -> Result<ConversationSnapshot, (&'static str, String)> {
    let owner = commit_control(store, runtime, conversation_id, patch, RevisionOwner::Control, commit, str::to_owned)?;
    Ok(hydrated_conversation_snapshot(store, runtime, &owner, locale))
}

/// Acknowledgement-only callers must not hydrate the live transcript or task history.
pub(crate) fn patch_control_ack(
    store: &Store, runtime: &ConversationRuntime, id: &str, patch: &Value,
) -> Result<(), ControlError> {
    commit_control(store, runtime, id, patch, RevisionOwner::Control, |_| Ok(()), |_| ())
}

fn commit_control<T>(
    store: &Store,
    runtime: &ConversationRuntime,
    conversation_id: &str,
    patch: &Value,
    revision_owner: RevisionOwner,
    commit: impl FnOnce(&nola_store::StoreTx<'_>) -> Result<(), nola_store::StoreError>,
    project: impl FnOnce(&str) -> T,
) -> Result<T, ControlError> {
    let conversation_id_owned = resolve_canonical_session_id(store, conversation_id);
    let conversation_id = conversation_id_owned.as_str();
    let field = |snake: &str, camel: &str| patch.get(snake).or_else(|| patch.get(camel));
    let permission = request_permission_profile(patch)
        .map_err(|error| ("invalid_permission_profile", error))?;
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
    let execution_backend = match field("execution_backend", "executionBackend") {
        None => None,
        Some(value) if value.is_null() => Some(None),
        Some(value) => match parse_execution_backend(value) {
            Some(id) => Some(Some(id)),
            None => return Err(("invalid_argument", "invalid execution_backend".into())),
        },
    };
    // Configuration edits already supply their own source and commit the pair in their callback.
    let requested = model.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let resolved = match (revision_owner, requested) {
        (RevisionOwner::Control, Some(name)) => {
            let cfg = crate::config::load_active_config(store);
            let pair = crate::config::resolve_requested_model_selection(store, &cfg, name);
            if pair.is_none() && (name.starts_with("configured:") || name.starts_with("conn:")) {
                let locale = crate::tui::i18n::TuiLocale::from_env_or_override(patch.str_non_empty(&["locale", "lang"]), None);
                return Err(("model_not_configured", locale.unavailable_model().into()));
            }
            pair
        }
        _ => None,
    };
    let canonical = resolved.as_ref().map(|(_, id)| json!(id));
    let model = canonical.as_ref().or(model);
    let _guard = conversation_commit_guard();
    let state = store
        .with_write_tx(|tx| {
            crate::continuity::authorize_tx(tx, conversation_id)?;
            if tx.conversation_deleted(conversation_id)? {
                return Ok(None);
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
            if permission.is_some() || model.is_some() || reasoning.is_some() || execution_backend.is_some() {
                let meta_key = session_meta_key(conversation_id);
                let mut meta = tx.get_kv(&meta_key)?.unwrap_or_else(|| json!({}));
                let revision = meta.i64_any(&["configurationRevision", "configuration_revision"]).unwrap_or(1).max(1);
                if let Some(profile) = permission {
                    write_explicit_permission(tx, conversation_id, &mut meta, profile, revision_owner)?;
                }
                let fields = meta.as_object_mut().ok_or_else(|| {
                    nola_store::StoreError::Other("invalid conversation metadata".into())
                })?;
                let mut selection_changed = false;
                if revision_owner == RevisionOwner::Control && model.is_some() {
                    selection_changed = clear_native_selection(tx, conversation_id)?;
                    fields.remove("modelSelectionId");
                    if let Some(mut session) = tx.get_session(conversation_id)? {
                        // A bare repeat must keep the current account, even when
                        // another connection is the default for the same model.
                        let id = model.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
                        let connection = session.model_connection.as_deref()
                            .filter(|_| id.is_some() && requested == id && id == session.model_id.as_deref())
                            .or_else(|| resolved.as_ref().map(|(connection, _)| connection.as_str()));
                        let changed = session.model_id.as_deref() != id || session.model_connection.as_deref() != connection;
                        if changed {
                            session.model_connection = connection.map(str::to_owned);
                            session.model_id = id.map(str::to_owned);
                            session.updated_at_ms = now_ms();
                            tx.upsert_session(&session)?;
                        }
                        selection_changed |= changed || fields.bool_any(&["modelExplicit", "model_explicit"]).unwrap_or(false) != id.is_some();
                        fields.remove("model_explicit");
                    }
                }
                if let Some(next_backend) = &execution_backend {
                    // Pinning the Bot's current backend changes future inheritance.
                    let previous = fields.val_any(&["execution_backend", "executionBackend"]).and_then(parse_execution_backend);
                    let explicit = fields.bool_any(&["executionBackendExplicit", "execution_backend_explicit"]).unwrap_or(false);
                    selection_changed |= previous != *next_backend || explicit != next_backend.is_some();
                    fields.remove("execution_backend");
                    fields.remove("execution_backend_explicit");
                    if let Some(id) = next_backend {
                        fields.insert("executionBackend".into(), Value::String(id.to_string()));
                        fields.insert("executionBackendExplicit".into(), json!(true));
                    } else {
                        fields.remove("executionBackend");
                        fields.remove("executionBackendExplicit");
                    }
                }
                // Use the revision from before this patch, even if it also edited permissions.
                if revision_owner == RevisionOwner::Control && selection_changed {
                    let next = revision.checked_add(1)
                        .ok_or_else(|| nola_store::StoreError::Other("configuration revision overflow".into()))?;
                    fields.insert("configurationRevision".into(), json!(next));
                }
                for (incoming, draft_key, meta_key, alias, explicit_key) in [
                    (
                        model,
                        "model_override",
                        "selectedModelId",
                        "selected_model_id",
                        "modelExplicit",
                    ),
                    (
                        reasoning,
                        "reasoning_effort",
                        "reasoningEffort",
                        "reasoning_effort",
                        "reasoningEffortExplicit",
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
                            fields.insert(explicit_key.into(), json!(true));
                        } else {
                            fields.remove(meta_key);
                            fields.remove(explicit_key);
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
            commit(tx)?;
            read_control(&tx.snapshot(), conversation_id).map(Some)
        })
        .map_err(crate::continuity::map_storage)?;
    let Some(state) = state else {
        return Err((
            "conversation_not_found",
            "Conversation no longer exists".into(),
        ));
    };
    runtime.set_control_state(conversation_id, state);
    if permission == Some(PermissionProfile::AllowAll) {
        runtime.interactions().approve_all_pending(conversation_id);
    }
    Ok(project(conversation_id))
}

type ControlError = (&'static str, String);

/// A paired client can select a shared folder before sending its first turn.
/// Resolve the owner and write the validated path in the same transaction, so a
/// stale picker cannot resurrect a deleted chat or overwrite a newer model.
pub(crate) fn assign_workspace(
    store: &Store, id: &str, root: String, paired_selection: bool,
) -> Result<nola_types::Session, ControlError> {
    let _guard = conversation_commit_guard();
    store.with_write_tx(|tx| {
        let current = session_in_snapshot(&tx.snapshot(), id)?;
        let owner = current.as_ref().map_or(id, |s| s.id.as_str());
        crate::continuity::authorize_tx(tx, owner)?;
        if tx.conversation_deleted(owner)? { return Ok(None); }
        let now = now_ms();
        let mut session = match current {
            Some(s) if s.workspace_root == root => return Ok(Some(s)),
            Some(s) => s,
            None if paired_selection && nola_types::is_session_uuid(id) => nola_types::Session {
                id: id.to_owned(), title: String::new(), workspace_root: String::new(),
                model_connection: None, model_id: None, created_at_ms: now, updated_at_ms: now,
            },
            None => return Ok(None),
        };
        session.workspace_root = root;
        session.updated_at_ms = now;
        tx.upsert_session(&session)?;
        Ok(Some(session))
    }).map_err(crate::continuity::map_storage)?
        .ok_or_else(|| ("conversation_not_found", "Conversation not found".into()))
}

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
    ] {
        if let Some(value) = body.get(source) {
            if !value.is_string() && !value.is_null() {
                return Err(("invalid_argument", format!("invalid {source}")));
            }
            patch[target] = value.clone();
        }
    }
    if !clear || body.get("permission_profile").is_some() {
        for key in ["permissionProfile", "permission_profile"] {
            if let Some(value) = body.get(key) { patch[key] = value.clone(); }
        }
    }
    if native.is_some() {
        if let Some(mode) = body["planMode"].as_bool() {
            patch["plan_mode"] = json!(mode);
        }
    }
    let mut result = None;
    let mut failure = None;
    let outcome = commit_control(store, runtime, id, &patch, RevisionOwner::Configuration, |tx| {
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
                    fields.remove("permissionProfileExplicit");
                    fields.remove("permission_profile_explicit");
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
        ConversationShelf::write(&mut meta, pinned, body.bool_any(&["isArchived", "is_archived"]), now_ms());
        if let Some(raw_backend) = body.get("executionBackend").or_else(|| body.get("execution_backend")) {
            let backend = parse_execution_backend(raw_backend);
            if backend.is_none()
                && !raw_backend.is_null()
                && !raw_backend.as_str().is_some_and(|s| s.trim().is_empty())
            {
                return Err(abort("invalid_argument", "invalid execution_backend".into()));
            }
            if let Some(id) = backend {
                meta["executionBackend"] = json!(id);
                meta["executionBackendExplicit"] = json!(true);
            } else if let Some(fields) = meta.as_object_mut() {
                fields.remove("executionBackend");
                fields.remove("executionBackendExplicit");
            }
            if let Some(fields) = meta.as_object_mut() {
                fields.remove("execution_backend");
                fields.remove("execution_backend_explicit");
            }
        }
        if let Some(model) = patch.get("model_override") {
            if !is_native { clear_native_selection(tx, id)?; }
            let next = model
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if next.is_none() || next != session.model_id { session.model_connection = None; }
            session.model_id = next;
        }
        // Some clients repeat a bare model with an empty source when saving
        // unrelated fields. Only a changed or cleared model drops the old binding.
        if let Some(source) = body.str_non_empty(&["selectedModelSource"]) {
            session.model_connection = Some(source.to_owned());
        }
        if let Some(selection) = body.get("modelSelectionId") {
            meta["modelSelectionId"] = selection.clone();
        } else if patch.get("model_override").is_some() {
            if let Some(fields) = meta.as_object_mut() { fields.remove("modelSelectionId"); }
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
        let settings_changed = is_native && body["shelfOnly"] != true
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
    }, |_| ());
    if let Some(err) = failure {
        return Err(err);
    }
    outcome?;
    result.ok_or(("storage_error", "missing session".into()))
}

/// A previously removed or device-only profile lives in native settings.
/// An explicit selection (including /model clear) replaces it atomically.
fn clear_native_selection(tx: &nola_store::StoreTx<'_>, id: &str) -> Result<bool, nola_store::StoreError> {
    let key = format!("conv_settings:{id}");
    let mut settings = read_settings(tx, &key)?;
    let fields = settings.as_object_mut()
        .ok_or_else(|| nola_store::StoreError::Other("invalid conversation settings".into()))?;
    if fields.remove("modelSelectionID").is_none() { return Ok(false); }
    tx.set_kv(&key, &json!(settings.to_string()))?;
    Ok(true)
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
    let owners = {
        // Always take verification first. Waiting for a Git operation must not
        // block unrelated conversation creation or control-state changes.
        let _verification = crate::verify_runtime::verify_mutation_guard();
        let _guard = conversation_commit_guard();
        let owners = store.delete_conversation_tree(
            conversation_id, |tx, ids| {
                crate::continuity::authorize_delete_tx(tx, conversation_id, ids)?;
                crate::verify_runtime::retire_conversation_runs(tx, ids)
            },
        )?;
        for owner in &owners {
            runtime.delete_conversation(owner);
        }
        owners
    };
    // Child processes can take time to exit. Never block unrelated control
    // patches or conversation creation on their termination.
    crate::external_pty::close_conversations(store, &owners);
    crate::orchestrator::stop_runs_of(store, &owners);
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
