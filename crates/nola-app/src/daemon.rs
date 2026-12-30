// SPDX-License-Identifier: AGPL-3.0-only
//! Single-writer Unix Domain Socket Application Service daemon (`nola server`).
//!
//! Synced with `apps/macos/Services/MacApplicationServiceClient.swift`,
//! `apps/ios/Services/IOSApplicationRuntime.swift`, and
//! `apps/android/app/src/main/java/com/nola/data/local/AndroidApplicationRuntime.kt`:
//! - Acquires exclusive `ServiceLock` and publishes `<db>.service.json` atomically.
//! - Authenticates every connecting peer via `SO_PEERCRED` / `getpeereid` (same EUID only).
//! - Persists canonical SHA-256 payload-bound idempotent `request_id` receipts.
//! - Spawns background automation scheduler and drains gracefully on parent-PID exit / signals.

use crate::product_settings::{ChatDefaultModelSelection, parse_chat_default_model_config};
use crate::runtime_state::{get_session_case_insensitive, resolve_canonical_session_id};
use crate::json_args::{
    pick_bool, pick_i64, pick_str, pick_str_non_empty, pick_u64, pick_val, JsonValueExt, KvExt,
    StorageErrExt,
};
use chrono::Utc;
use nola_engine::{compact_session_now, load_session_plan, load_session_todos};
use nola_llm::LlmClient;
use nola_modules::a2ui::{
    catalog_digest, commit_ui_submission, list_conversation_surfaces, preview_ui_surface,
    read_ui_surface_changes, read_ui_surface_revision, UiDraftPreviewInput, UiInteraction,
    UiSurfaceIdentity, UiSurfaceRevisionRef, DEFAULT_CATALOG_ID,
    MAX_ACTIVE_SURFACES_PER_CONVERSATION,
};
use nola_modules::scheduler::{spawn_host_scheduler, SchedulerRouteResolver};
use nola_modules::{effective_mcp_servers, ModulesSuite};
#[cfg(unix)]
use nola_store::{default_socket_path, ServiceLock};
use nola_store::{
    EventPage, HistoryBoundary, Store, SyncChangeRecord,
    PROTOCOL_VERSION,
};
use nola_types::{ new_id, now_ms, presentation::ConversationShelf, sha256_hex, GoalRecord, GoalStatus, MemoryItem, PermissionProfile, Session, };
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
#[cfg(unix)]
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
#[cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};

mod compaction_aux;
mod command_contract;
use command_contract::is_mutating_command;
mod activity;
pub(crate) mod context;
pub(crate) mod conversation_access;
pub(crate) mod live_journal;
pub(crate) use conversation_access::conversation_system_source_allowed;
pub(crate) mod domain;
pub(crate) mod projection;
pub(crate) mod rooms;
pub(crate) use nola_modules::source_access::{conversation_source_allowed, SourceAccess};
mod remote_submission;
mod remote_terminal;
mod run_journal;
mod host_run;
pub(crate) use host_run::{host_worker_birth, recover_embedded_turns};
use host_run::finish_dead_host_worker;
pub(crate) use host_run::host_worker_alive;

#[allow(unused_imports)]
pub(crate) use domain::{
    github_skills_install, github_skills_search,
    normalize_wire_protocol,
};
#[allow(unused_imports)]
pub(crate) use rooms::canonical_agent_directory_payload;
pub(crate) use rooms::dispatch_agent_room_command;
pub(crate) use run_journal::{ build_and_store_terminal_seal, journal_identity_value, publish_journal_part, };

use compaction_aux::{
    dispatch_auxiliary_invocation, dispatch_evaluate_compaction_maintenance,
    dispatch_list_conversation_auxiliary_sources, dispatch_load_auxiliary_source_slot,
    dispatch_step_compaction_summary,
};
use context::{
    build_context_usage_json, build_conversation_projection_response, dispatch_context_command,
    load_conversation_settings_str, read_permission_state, resolve_remote_model_profile,
};
use domain::dispatch_domain_command;
use remote_terminal::{
    dispatch_begin_receive_assistant_run_terminal, dispatch_commit_received_assistant_run_terminal,
    dispatch_stage_assistant_run_terminal_manifest,
};
use projection::{
    append_projection_event, dispatch_acknowledge_agent_command,
    dispatch_apply_active_permission_policy,
    dispatch_claim_next_agent_command,
    dispatch_execute_task_cancellation_for_effect, dispatch_execute_ui_tool,
    dispatch_inspect_cancellation_process_owners, dispatch_load_mobile_task_wake_plan,
    dispatch_peek_agent_command, dispatch_projection_cursor_wait, dispatch_projection_event_suffix,
    dispatch_projection_snapshot, dispatch_queue_task_guidance,
    dispatch_read_admitted_remote_run_identity, dispatch_read_conversation_part_derivation,
    dispatch_read_conversation_tool_source_range, dispatch_receive_remote_expert_parent_admission,
    dispatch_release_agent_command_lease, dispatch_request_task_cancellation,
    dispatch_validate_cancellation_process_observations, latest_projection_sequence,
};
use rooms::{dispatch_expert_template_command, dispatch_reconcile_room_routing};
use run_journal::{
    decode_std_base64, dispatch_assistant_journal_reception_state, dispatch_begin_assistant_turn,
    dispatch_claim_committed_host_requests, dispatch_heartbeat_effect_delivery,
    dispatch_inspect_run_process_owners, dispatch_load_committed_host_requests,
    dispatch_load_host_execution_state, dispatch_load_run_delivery_ownership,
    dispatch_load_runtime_effect_work_schedule, dispatch_local_assistant_journal_head,
    dispatch_local_assistant_run_terminal_seal, dispatch_local_run_assistant_journal_heads,
    dispatch_local_run_message_admission_head, dispatch_next_assistant_journal_content,
    dispatch_open_assistant_journal_snapshot, dispatch_read_assistant_journal,
    dispatch_read_assistant_journal_record_chunk,
    dispatch_read_local_assistant_run_terminal_manifest, dispatch_read_run_message_admissions,
    dispatch_read_source_submission_receipt, dispatch_receive_assistant_journal_record,
    dispatch_receive_run_message_admissions, dispatch_recover_expired_run_deliveries,
    dispatch_reduce_and_accept_host_response, dispatch_reduce_and_commit_active_submission,
    dispatch_register_source_submission, dispatch_reject_source_submission,
    dispatch_run_message_admission_reception_state,
};

fn slice_utf8_byte_range(text: &str, offset: usize, limit: usize, advance_start: bool, ensure_progress: bool) -> (usize, usize, &str) {
    let total = text.len();
    let mut start = offset.min(total);
    if advance_start {
        while start < total && !text.is_char_boundary(start) { start += 1; }
    } else { while start > 0 && !text.is_char_boundary(start) { start -= 1; } }
    let mut end = start.saturating_add(limit).min(total);
    while end > start && !text.is_char_boundary(end) { end -= 1; }
    if ensure_progress && end == start && start < total {
        let ch_len = text[start..].chars().next().map_or(0, char::len_utf8);
        end = (start + ch_len).min(total);
    }
    (start, end, &text[start..end])
}

fn parse_u64_flex(v: &Value) -> Option<u64> { v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())) }

fn load_assistant_journal_parts_by_prefix(
    store: &Store,
    conv_filter: Option<&str>,
    run_filter: Option<&str>,
    assistant_filter: Option<&str>,
) -> Result<Vec<Value>, (&'static str, String)> {
    let raw_parts: Vec<Value> = match (conv_filter, run_filter) {
        (Some(c), Some(r)) if !c.is_empty() && !r.is_empty() => store
            .list_module_records_with_prefix::<Value>("assistant_journal_part", &format!("{c}:{r}:")).storage_err()?,
        (Some(c), None) if !c.is_empty() => store.list_module_records_with_prefix::<Value>("assistant_journal_part", &format!("{c}:"))
            .storage_err()?,
        _ => store.list_module_records::<Value>("assistant_journal_part").storage_err()?,
    };
    Ok(raw_parts.into_iter().filter(|p| {
            conv_filter.is_none_or(|c| p.pointer("/identity/conversation_id").and_then(Value::as_str) == Some(c))
                && run_filter.is_none_or(|r| p.pointer("/identity/run_id").and_then(Value::as_str) == Some(r))
                && assistant_filter.is_none_or(|a| p.pointer("/identity/assistant_message_id").and_then(Value::as_str) == Some(a))
        }).collect())
}

#[cfg(unix)]
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
#[cfg(unix)]
const MAX_CONCURRENT_DAEMON_CLIENTS: usize = 32;

static WRITE_MUTEX: Mutex<()> = Mutex::new(());

/// A Mac-managed host shares its database with the application scheduler.
/// Independent CLI, daemon and Web hosts retain their own scheduler.
pub(crate) fn start_host_scheduler(suite: &Arc<ModulesSuite>, store: &Store, timeout_seconds: u64) -> Option<Arc<AtomicBool>> {
    crate::orchestrator::recover_interrupted_runs(store);
    if cfg!(target_os = "macos") && std::env::var("NOLA_MAC_SCHEDULER_OWNER").as_deref() == Ok("application")
    { return None; }
    Some(spawn_host_scheduler(Arc::clone(suite), LlmClient::new(timeout_seconds).ok().map(Arc::new), scheduler_route_resolver(store.clone())))
}

/// Route resolver for the background scheduler: reloads the active config and resolves the
/// model route on every job run so model/config changes apply without restarting the daemon.
pub(crate) fn scheduler_route_resolver(store: Store) -> SchedulerRouteResolver {
    Arc::new(move || { let cfg = crate::config::load_active_config(&store); crate::config::resolve_model_route(&cfg).ok() })
}

/// SQLite owns active runs, scoped to this Store. A process-wide map keyed
/// only by conversation ID would expose other stores and stale completions.
pub fn register_active_run(store: &Store, conv_id: &str, run_info: Value) {
    if conv_id.trim().is_empty() { return; }
    let _ = store.set_kv(&format!("current_run:{conv_id}"), &run_info);
}

/// Clear the durable active run marker.
pub fn clear_active_run(store: &Store, conv_id: &str) {
    if conv_id.trim().is_empty() { return; }
    let _ = store.set_kv(&format!("current_run:{conv_id}"), &Value::Null);
}

/// Reconcile orphaned `current_run:*` KV entries, `exact_run_invocation:*` entries, and
/// `durable_task` module records left in `"running"` status from prior dead processes.
/// Transitions them to `"interrupted"`, clears stale active run markers, and emits
/// projection updates so connected clients immediately drop stale Running UI locks.
pub fn reconcile_orphaned_runs_on_startup(store: &Store) -> (usize, usize) {
    let mut reconciled_runs = 0usize;
    let mut reconciled_tasks = 0usize;
    let mut affected_conversations: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    let now = now_ms();
    let mut pending_model_decisions = HashSet::new();

    // 1. Reconcile stale `current_run:<conv_id>` KV entries from prior crashed processes.
    if let Ok(entries) = store.list_kv_prefix("current_run:") {
        for (key, val) in entries {
            if val.is_null() { continue; }
            let conv_id = key.strip_prefix("current_run:").unwrap_or("").trim();
            if conv_id.is_empty() { continue; }
            let status = val.str_or(&["status"], "running");
            let is_active = matches!(status.to_ascii_lowercase().as_str(), "" | "running" | "queued" | "pending" | "active" | "in_progress");
            if let Some(alive) = host_worker_alive(&val) {
                if !alive && finish_dead_host_worker(store, &val).is_ok() {
                    reconciled_runs += 1;
                    affected_conversations.insert(conv_id.to_owned());
                }
                continue;
            }
            if !is_active { continue; }
            let run_id = val.str_non_empty(&["run_id"]).map(ToString::to_string);
            if let Some(rid) = &run_id {
                match run_journal::retain_unknown_model_on_restart(store, conv_id, rid, now) {
                    Ok(false) => {}
                    // Keep ownership on storage error so a later startup can recover.
                    Ok(true) | Err(_) => {
                        pending_model_decisions.insert((conv_id.to_owned(), rid.clone()));
                        continue;
                    }
                }
            }
            clear_active_run(store, conv_id);
            if let Some(ref rid) = run_id {
                let inv_key = format!("exact_run_invocation:{conv_id}:{rid}");
                if let Ok(Some(mut inv)) = store.get_kv(&inv_key) {
                    let inv_status = inv.str_or(&["status"], "");
                    if matches!(inv_status.to_ascii_lowercase().as_str(), "running" | "queued" | "pending" | "active" | "in_progress") {
                        if let Some(obj) = inv.as_object_mut() {
                            obj.insert("status".into(), json!("interrupted"));
                            obj.insert("ended_at_ms".into(), json!(now));
                            obj.entry("error").or_insert_with(|| {
                                json!("run interrupted after daemon restart or crash")
                            });
                        }
                        let _ = store.set_kv(&inv_key, &inv);
                    }
                }
            }
            affected_conversations.insert(conv_id.to_string());
            reconciled_runs += 1;
        }
    }

    // 1b. Reconcile any orphaned non-terminal `exact_run_invocation:*` entries without an active `current_run:*`.
    if let Ok(entries) = store.list_kv_prefix("exact_run_invocation:") {
        for (key, mut inv) in entries {
            let inv_status = inv.str_or(&["status"], "");
            if !matches!(inv_status.to_ascii_lowercase().as_str(), "running" | "queued" | "pending" | "active" | "in_progress") { continue; }
            if let Some(cid) = inv["conversation_id"].as_str() {
                if inv["run_id"].as_str().is_some_and(|run| {
                    pending_model_decisions.contains(&(cid.to_owned(), run.to_owned()))
                }) { continue; }
                if store.get_kv(&format!("current_run:{cid}")).ok().flatten()
                    .is_some_and(|owner| owner["run_id"] == inv["run_id"] && host_worker_alive(&owner) == Some(true)) { continue; }
            }
            if let Some(obj) = inv.as_object_mut() {
                obj.insert("status".into(), json!("interrupted"));
                obj.insert("ended_at_ms".into(), json!(now));
                obj.entry("error")
                    .or_insert_with(|| json!("run interrupted after daemon restart or crash"));
            }
            let _ = store.set_kv(&key, &inv);
            if let Some(conv_id) = key.strip_prefix("exact_run_invocation:").and_then(|rest| rest.split(':').next()).map(str::trim)
                .filter(|s| !s.is_empty())
            { affected_conversations.insert(conv_id.to_string()); }
            reconciled_runs += 1;
        }
    }

    // 2. Reconcile stale `"running"` `durable_task` module records.
    if let Ok(tasks) = store.list_module_records::<Value>("durable_task") {
        for mut task in tasks {
            let is_running = task.str_any(&["status"]).is_some_and(|s| s.eq_ignore_ascii_case("running"));
            if !is_running { continue; }
            let Some(task_id) = task.str_non_empty(&["task_id"]).map(ToString::to_string)
            else { continue; };
            if let Some(obj) = task.as_object_mut() {
                obj.insert("status".into(), json!("interrupted"));
                obj.insert("cancelling".into(), json!(false));
                if obj.get("ended_at_ms").is_none_or(Value::is_null) { obj.insert("ended_at_ms".into(), json!(now)); }
                if obj.get("error").is_none_or(Value::is_null) {
                    obj.insert(
                        "error".into(),
                        json!("task interrupted after daemon restart or crash"),
                    );
                }
                obj.insert("last_event_summary".into(), json!("Interrupted"));
            }
            if store.put_module_record("durable_task", &task_id, &task).is_ok()
            {
                reconciled_tasks += 1;
                if let Some(sid) = task.str_non_empty(&["session_id"])
                {
                    clear_active_run(store, sid);
                    affected_conversations.insert(sid.to_string());
                }
                if let Some(psid) = task.str_non_empty(&["parent_session_id"])
                { affected_conversations.insert(psid.to_string()); }
            }
        }
    }

    // 2b. Reconcile orphaned `"running"` `automation_run` module records left behind by a crash/restart.
    if let Ok(runs) = store.list_module_records::<Value>("automation_run") {
        for mut run in runs {
            let is_running = run.str_any(&["status"]).is_some_and(|s| s.eq_ignore_ascii_case("running"));
            if !is_running { continue; }
            let Some(run_id) = run.str_non_empty(&["id"]).map(ToString::to_string) else { continue; };
            if let Some(obj) = run.as_object_mut() {
                obj.insert("status".into(), json!("interrupted"));
                obj.insert("updated_at_ms".into(), json!(now));
                if obj.get("finished_at_ms").is_none_or(Value::is_null) {
                    obj.insert("finished_at_ms".into(), json!(now));
                }
                if obj.get("error").is_none_or(Value::is_null) && obj.get("error_json").is_none_or(Value::is_null) {
                    obj.insert("error".into(), json!("automation run interrupted after daemon restart or crash"));
                }
            }
            if store.put_module_record("automation_run", &run_id, &run).is_ok() {
                reconciled_runs += 1;
            }
        }
    }

    // 2c. Prune unbounded historical `cmd_receipt:*` rows so debounced keystroke mutations
    //     cannot bloat SQLite `kv` indefinitely across restarts.
    const MAX_RETAINED_CMD_RECEIPTS: usize = 2_000;
    if let Ok(receipts) = store.list_kv_prefix("cmd_receipt:") {
        if receipts.len() > MAX_RETAINED_CMD_RECEIPTS {
            let mut ranked: Vec<(i64, String)> = receipts
                .into_iter()
                .map(|(k, v)| {
                    let ts = v.get("updated_at_ms")
                        .or_else(|| v.get("created_at_ms"))
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    (ts, k)
                })
                .collect();
            ranked.sort_by_key(|(ts, _)| *ts);
            let excess = ranked.len() - MAX_RETAINED_CMD_RECEIPTS;
            let _ = store.with_write_tx(|tx| {
                for (_, key) in ranked.into_iter().take(excess) {
                    let _ = tx.delete_kv(&key);
                }
                Ok(())
            });
        }
    }

    // 3. Emit projection updates for every reconciled conversation and the global list scope.
    for conv_id in &affected_conversations {
        append_projection_event(
            store,
            conv_id,
            json!({"type": "run_interrupted", "status": "interrupted", "reason": "daemon_startup_reconciliation", "reconciled_at_ms": now}),
        );
    }
    if !affected_conversations.is_empty() {
        let conv_ids: Vec<&String> = affected_conversations.iter().collect();
        let _ = store.append_event(
            "__proj__:__conversations__",
            "projection",
            json!({
                "event_id": new_id(), "mutation": { "type": "startup_reconciliation", "conversations": conv_ids,
                "reconciled_runs": reconciled_runs, "reconciled_tasks": reconciled_tasks }, "occurred_at": Utc::now().to_rfc3339()
            }),
            50_000,
        );
    }

    (reconciled_runs, reconciled_tasks)
}

fn durable_tasks(store: &Store, owner: &str) -> Result<Vec<Value>, nola_store::StoreError> {
    store.with_read_snapshot(|view| {
        Ok(view.task_records(&["durable_task"], &[owner])?.into_iter().map(|(row, _)| row).collect())
    })
}

fn lookup_active_run(store: &Store, conv_id: &str) -> Option<Value> {
    if conv_id.trim().is_empty() { return None; }
    if let Ok(Some(val)) = store.get_kv(&format!("current_run:{conv_id}")) { if !val.is_null() { return Some(val); } }
    // Fall back to live running `durable_task` module records for this conversation.
    if let Ok(tasks) = durable_tasks(store, conv_id) {
        if let Some(t) = tasks.into_iter().find(|t| {
            t.str_any(&["status"]) == Some("running")
        }) {
            return Some(json!({
                "conversation_id": conv_id, "run_id": t.get("task_id").cloned().unwrap_or(Value::Null),
                "assistant_message_id": t.str_any(&["task_id"]).map(|tid| format!("{tid}:assistant")), "status": "running", "task": t
            }));
        }
    }
    None
}

/// The foreground owner is persisted separately from independently running child tasks.
pub(crate) fn foreground_run(store: &Store, conversation: &str) -> Result<Option<Value>, (&'static str, String)> {
    store.with_kv_snapshot(|read| {
            let Some(mut owner) = read(&format!("current_run:{conversation}"))?.filter(|v| !v.is_null())
            else { return Ok(None); };
            let id = owner["run_id"].as_str().filter(|id| !id.is_empty()).ok_or_else(|| {
                    nola_store::StoreError::Other("Missing foreground run identity".into())
                })?;
            let closed = |status: &Value| {
                matches!(status.as_str(), Some("completed" | "finished" | "sealed" | "failed" | "cancelled" | "interrupted" | "incomplete"))
            };
            if closed(&owner["status"]) { return Ok(None); }
            if let Some(run) = read(&format!("committed_run:{id}"))? {
                if run["conversation_id"] == conversation && closed(&run["status"]) { return Ok(None); }
            }
            if let Some(seal) = read(&format!("run_terminal_seal:{conversation}:{id}"))? {
                if seal["identity"]["conversation_id"] == conversation && seal["identity"]["run_id"] == id
                { return Ok(None); }
            }
            // The execution location used to be exposed as the kind of foreground work.
            if owner["kind"] == "local" { owner["kind"] = json!("conversation"); }
            Ok(Some(owner))
        }).storage_err()
}

fn load_durable_permission_grants(store: &Store, conv_id: Option<&str>) -> Vec<Value> {
    let mut grants: Vec<Value> = Vec::new();
    let mut seen_ids: HashSet<String> = HashSet::new();

    if let Ok(records) = store.list_module_records::<Value>("permission_grant") {
        for rec in records {
            let active = rec.bool_any(&["active"]).unwrap_or(true);
            if !active { continue; }
            let rec_session = rec.str_any(&["session_id", "conversation_id"]).filter(|s| !s.trim().is_empty() && *s != "global");
            let matches_conv = match (conv_id, rec_session) { (Some(cid), Some(rs)) => rs == cid, _ => true, };
            if !matches_conv { continue; }
            let gid = rec.str_or(&["id", "grant_id"], "").to_string();
            if gid.is_empty() || seen_ids.insert(gid) { grants.push(rec); }
        }
    }

    if let Some(cid) = conv_id.filter(|s| !s.trim().is_empty()) {
        if let Ok(Some(Value::Array(conv_grants))) = store.get_kv(&format!("conv_grants:{cid}")) {
            for g in conv_grants {
                let gid = g.str_or(&["id", "grant_id"], "").to_string();
                if gid.is_empty() || seen_ids.insert(gid) { grants.push(g); }
            }
        }
    }
    grants
}

fn load_pending_permission_requests(store: &Store, conv_id: Option<&str>) -> Vec<Value> {
    let Some(cid) = conv_id.filter(|s| !s.trim().is_empty()) else { return Vec::new(); };
    let mut pending = store.get_kv(&format!("pending_permissions:{cid}")).ok().flatten().and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    if let Ok(Some(Value::Array(waits))) = store.get_kv(&format!("open_waits:{cid}")) {
        for w in waits {
            let kind = w.str_or(&["kind", "type"], "");
            if matches!(kind, "permission" | "approval" | "request_permission") { pending.push(w); }
        }
    }
    pending
}

#[cfg(unix)]
struct ActiveClientGuard(Arc<AtomicUsize>);

#[cfg(unix)]
impl Drop for ActiveClientGuard {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::SeqCst); }
}

pub fn run_daemon(store: Store, suite: Arc<ModulesSuite>, db_path: &Path, args: &[String]) -> Result<u8, String> {
    #[cfg(not(unix))]
    {
        let _ = (store, suite, db_path, args);
        return Err("UDS daemon requires Unix".into());
    }

    #[cfg(unix)]
    {
        crate::config::bind_store_vault_path(&store, &crate::config::default_vault_path(db_path))?;
        let mut socket_path = default_socket_path(db_path);
        let mut parent_pid: Option<i32> = None;
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--socket" => {
                    if let Some(p) = args.get(i + 1) { socket_path = PathBuf::from(p); }
                    i += 1;
                }
                "--parent-pid" => {
                    if let Some(p) = args.get(i + 1).and_then(|s| s.parse::<i32>().ok()) { if p > 1 { parent_pid = Some(p); } }
                    i += 1;
                }
                "--archive-incompatible-store"
                    if args.get(i + 1).is_some_and(|next| !next.starts_with('-')) => { i += 1; }
                _ => {}
            }
            i += 1;
        }

        // It ends with the app that started it, like the replies of that app do.
        if parent_pid.is_some() { crate::orchestrator::keeper::this_program_ends_early(); }
        let _lock = ServiceLock::acquire(db_path, &socket_path).map_err(|e| format!("failed to acquire single-writer lock: {e}"))?;
        let _ = reconcile_orphaned_runs_on_startup(&store);
        crate::continuity::finish_interrupted_turns(&store);
        if socket_path.exists() { let _ = std::fs::remove_file(&socket_path); }
        let listener = UnixListener::bind(&socket_path).map_err(|e| format!("failed to bind UDS {}: {e}", socket_path.display()))?;
        listener.set_nonblocking(true).map_err(|e| format!("failed to set UDS nonblocking: {e}"))?;
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600));
        }

        let shutdown = Arc::new(AtomicBool::new(false));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&shutdown));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&shutdown));

        let scheduler_stop = start_host_scheduler(&suite, &store, 120);

        let parent_watcher = parent_pid.map(|ppid| {
            let sock_cleanup = socket_path.clone();
            let shutdown_flag = Arc::clone(&shutdown);
            std::thread::spawn(move || {
                while !shutdown_flag.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(500));
                    let alive = unsafe { libc::kill(ppid, 0) == 0 }
                        || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                    if !alive {
                        let _ = std::fs::remove_file(&sock_cleanup);
                        shutdown_flag.store(true, Ordering::Release);
                        break;
                    }
                }
            })
        });

        println!("Nola v2 Application Service listening on {} (protocol v{})", socket_path.display(), PROTOCOL_VERSION);
        let _ = std::io::stdout().flush();

        let active_clients = Arc::new(AtomicUsize::new(0));
        let mut client_handles: Vec<std::thread::JoinHandle<()>> = Vec::new();
        use std::os::unix::io::AsRawFd;
        let listener_fd = listener.as_raw_fd();

        while !shutdown.load(Ordering::Acquire) {
            client_handles.retain(|h| !h.is_finished());
            let mut pfd = libc::pollfd {
                fd: listener_fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let poll_rc = unsafe { libc::poll(&mut pfd, 1, 50) };
            if poll_rc < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted { continue; }
                if shutdown.load(Ordering::Acquire) { break; }
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            if poll_rc == 0 { continue; }
            // Drain all queued incoming UDS connections immediately without sleeping.
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        if !peer_matches_euid(&stream) { continue; }
                        if active_clients.fetch_add(1, Ordering::SeqCst)
                            >= MAX_CONCURRENT_DAEMON_CLIENTS
                        {
                            active_clients.fetch_sub(1, Ordering::SeqCst);
                            continue;
                        }
                        let client_guard = ActiveClientGuard(Arc::clone(&active_clients));
                        let store_c = store.clone();
                        let suite_c = Arc::clone(&suite);
                        let handle = std::thread::spawn(move || {
                            let _guard = client_guard;
                            handle_client(stream, &store_c, &suite_c);
                        });
                        client_handles.push(handle);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => { break; }
                    Err(_) => { break; }
                }
            }
        }

        // Graceful shutdown: stop scheduler, unlink socket, and drain active clients briefly.
        if let Some(stop) = scheduler_stop { stop.store(true, Ordering::Relaxed); }
        let _ = std::fs::remove_file(&socket_path);
        crate::orchestrator::ExternalAgentOrchestrator::global().close(&store);

        let drain_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < drain_deadline && active_clients.load(Ordering::SeqCst) > 0 { std::thread::sleep(Duration::from_millis(25)); }
        for handle in client_handles { if handle.is_finished() { let _ = handle.join(); } }
        if let Some(watcher) = parent_watcher { if watcher.is_finished() { let _ = watcher.join(); } }

        Ok(0)
    }
}

#[cfg(unix)]
fn peer_matches_euid(stream: &UnixStream) -> bool {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    use std::os::unix::io::AsRawFd;
    #[cfg(target_os = "linux")]
    {
        let mut cred = libc::ucred {
            pid: 0,
            uid: 0,
            gid: 0,
        };
        let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockopt(stream.as_raw_fd(), libc::SOL_SOCKET, libc::SO_PEERCRED, (&mut cred as *mut libc::ucred).cast(), &mut len)
        };
        rc == 0 && cred.uid == unsafe { libc::geteuid() }
    }
    #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
    {
        let mut euid: libc::uid_t = 0;
        let mut egid: libc::gid_t = 0;
        let rc = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut euid, &mut egid) };
        rc == 0 && euid == unsafe { libc::geteuid() }
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
    {
        let _ = stream;
        false
    }
}

#[cfg(unix)]
fn handle_client(mut stream: UnixStream, store: &Store, suite: &ModulesSuite) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let cloned = match stream.try_clone() { Ok(s) => s, Err(_) => return, };
    let mut reader = BufReader::new(cloned.take((MAX_FRAME_BYTES as u64) + 1));
    let mut line = String::new();
    let n = match reader.read_line(&mut line) {
        Ok(0) => return,
        Ok(n) => n,
        Err(_) => return,
    };
    let resp = if n > MAX_FRAME_BYTES {
        json!({
            "protocol_version": PROTOCOL_VERSION,
            "status": "rejected",
            "error": {"message": format!("frame exceeds {MAX_FRAME_BYTES} byte limit")}
        })
    } else {
        match serde_json::from_str::<Value>(line.trim()) {
            Ok(req) => handle_envelope(store, suite, &req),
            Err(e) => json!({
                "protocol_version": PROTOCOL_VERSION,
                "status": "rejected",
                "error": {"message": format!("invalid JSON request: {e}")}
            }),
        }
    };
    if let Ok(mut bytes) = serde_json::to_vec(&resp) {
        bytes.push(b'\n');
        let _ = stream.write_all(&bytes);
    }
}

pub(crate) fn canonical_json_value(v: &Value) -> Value {
    match v { Value::Object(map) => { let mut sorted: BTreeMap<&String, Value> = BTreeMap::new();
    for (k, val) in map { sorted.insert(k, canonical_json_value(val)); } let mut out = serde_json::Map::new();
    for (k, val) in sorted { out.insert(k.clone(), val); } Value::Object(out) }
    Value::Array(arr) => Value::Array(arr.iter().map(canonical_json_value).collect()), other => other.clone(), }
}

fn command_payload_digest(req: &Value) -> String {
    let canonical = canonical_json_value(req.get("command").unwrap_or(&Value::Null)); sha256_hex(canonical.to_string().as_bytes())
}

fn extract_sub_command(args: &Value) -> (&str, &Value) {
    if let Some(sub) = args.val_any(&["command", "operation"]) {
        let op = sub.get("type").or_else(|| sub.get("kind")).or_else(|| sub.get("action")).or_else(|| sub.get("operation"))
            .or(Some(sub)).and_then(|v| v.as_str()).unwrap_or("");
        let payload = if sub.is_object() { sub } else { args };
        return (op, payload);
    }
    if let Some(action) = args.str_any(&["action"]) { return (action, args); }
    if let Some(ty) = args.str_any(&["type"]) {
        if !matches!(
            ty,
            "model" | "skill" | "memory" | "automation" | "mcp" | "data_source" | "agent_room" | "context" | "conversation_plan"
                | "runtime_task" | "host_expert_template_operation" | "native_expert_host_operation"
        ) { return (ty, args); }
    }
    ("list", args)
}

// Keep the acknowledgement durable without archiving a copy of every draft,
// attachment and live turn on every keystroke. The receipt identity and revision
// are immutable. The returned runtime projection is always the current one.
fn materialize_receipt(store: &Store, record: &Value) -> Value {
    let mut receipt = record.get("receipt").unwrap_or(record).clone();
    if let Some(id) = record.get("control_conversation_id").and_then(Value::as_str) {
        let runtime = crate::shared_conversation_runtime();
        receipt["result"] = json!(crate::runtime_state::hydrated_conversation_snapshot(store, &runtime, id, None));
    }
    if let Some(id) = record.get("relay_client_tunnel").and_then(Value::as_str) {
        if let Some(info) = crate::relay::client_tunnel_info(store, id) {
            receipt["result"] = info;
        } else {
            // A prior process's loopback address and token are no longer usable.
            // Keep the request ID reserved, but never reopen a tunnel on replay.
            if let Some(obj) = receipt.as_object_mut() {
                obj.remove("result");
                obj.remove("committed_revision");
            }
            receipt["status"] = json!("rejected");
            receipt["error"] = daemon_error_payload("relay_connect_failed", "Relay tunnel has closed. Reconnect.");
        }
    }
    receipt
}

fn control_receipt(
    store: &Store,
    args: &Value,
    request_id: &str,
    client_id: &str,
    received_at: &str,
    digest: &str,
) -> Result<Value, (&'static str, String)> {
    let id = args.req_str_non_empty(&["conversation_id", "session_id", "id"], "invalid_params", "missing conversation_id")?;
    let locale = args.str_non_empty(&["locale"]).map(|name| crate::continuity::locale(Some(name)));
    let mut receipt = Value::Null;
    let snapshot = crate::runtime_state::patch_control_with_commit(
        store,
        &crate::shared_conversation_runtime(),
        id,
        args.get("patch").unwrap_or(args),
        locale,
        |tx| {
            let key = format!("cmd_receipt:{request_id}");
            // Another process may have committed between lookup and BEGIN.
            // Roll back instead of replacing its receipt or replaying its edit.
            if tx.get_kv(&key)?.is_some() { return Err(nola_store::StoreError::Other("receipt already exists".into())); }
            let revision = tx.get_kv("app_committed_revision")?.and_then(|v| v.as_u64()).unwrap_or(0).checked_add(1)
                .ok_or_else(|| nola_store::StoreError::Other("revision overflow".into()))?;
            receipt = json!({
                "protocol_version": PROTOCOL_VERSION, "client_id": client_id, "request_id": request_id,
                "received_at": received_at, "completed_at": Utc::now().to_rfc3339(), "status": "committed", "committed_revision": revision
            });
            tx.set_kv("app_committed_revision", &json!(revision))?;
            tx.set_kv(&key, &json!({"payload_digest": digest, "control_conversation_id": id, "receipt": receipt}))
        },
    )?;
    receipt["result"] = json!(snapshot);
    Ok(receipt)
}

/// Process a complete UDS / FFI JSON envelope with canonical-payload idempotent `request_id` receipts.
/// Conforms strictly to Android `ApplicationReceiptValidation` & iOS/macOS receipt contracts.
pub fn handle_envelope(store: &Store, suite: &ModulesSuite, req: &Value) -> Value {
    let received_at = Utc::now().to_rfc3339();
    let request_id = req.str_or(&["request_id"], "").to_string();
    let client_id = req.str_or(&["client_id"], "").to_string();
    let cmd_type = req.get("command").and_then(|c| c.get("type")).and_then(|v| v.as_str()).unwrap_or("");
    let mut cmd_args = req.get("command").and_then(|c| c.get("arguments").or(Some(c))).cloned().unwrap_or_else(|| json!({}));
    if let Some(env_exp_rev) = req.get("expected_revision").filter(|v| !v.is_null()) {
        if let Some(obj) = cmd_args.as_object_mut() { obj.insert("__envelope_expected_revision".into(), env_exp_rev.clone()); }
    }

    let _handoff_scope = crate::continuity::request_scope(req.get("handoff_key").and_then(Value::as_str));
    // An answer is temporary and must never be stored in the command journal
    // or serialize a live host turn behind an outbound model request.
    let ephemeral = cmd_type == "conversation_side_question"
        || (cmd_type == "slash_command_execute" && crate::slash_commands::is_side_question(&cmd_args));
    // Never hold the process-wide WRITE_MUTEX across long-running external network/subprocess
    // commands (their SQLite writes are already serialized by Store's write transaction lock),
    // otherwise every concurrent draft save, approval, and turn submission blocks up to 30s.
    let skips_global_write_mutex = matches!(
        cmd_type,
        "custom_tool_test"
            | "relay_client_start"
            | "relay_client_stop"
            | "relay_test"
            | "backup"
            | "compact_conversation"
            | "model_endpoint_discover"
            | "model_connection_probe"
            | "local_model_download_start"
            | "plugin_test"
    );
    let is_mutation = !ephemeral && is_mutating_command(cmd_type, &cmd_args);
    let _write_guard = if is_mutation && !skips_global_write_mutex {
        Some(WRITE_MUTEX.lock().unwrap_or_else(|e| e.into_inner()))
    } else { None };

    let payload_digest = if is_mutation && !request_id.is_empty() {
        Some(command_payload_digest(req))
    } else { None };

    if let Some(ref digest) = payload_digest {
        let receipt_key = format!("cmd_receipt:{request_id}");
        if let Ok(Some(existing)) = store.get_kv(&receipt_key) {
            if let (Some(stored_digest), Some(stored_receipt)) = (existing.str_any(&["payload_digest"]), existing.get("receipt")) {
                if stored_digest == digest && stored_receipt["client_id"] == client_id { return materialize_receipt(store, &existing); }
                return json!({
                    "protocol_version": PROTOCOL_VERSION,
                    "client_id": client_id,
                    "request_id": request_id,
                    "received_at": received_at,
                    "completed_at": Utc::now().to_rfc3339(),
                    "status": "rejected",
                    "error": daemon_error_payload(
                        "idempotency_conflict",
                        format!("request_id '{request_id}' was already used with a different command payload"),
                    )
                });
            }
            return existing;
        }
    }

    let dispatch_result = match (cmd_type, payload_digest.as_deref()) {
        ("conversation_control_patch", Some(digest)) => {
            match control_receipt(store, &cmd_args, &request_id, &client_id, &received_at, digest) {
                Ok(receipt) => return receipt,
                Err(error) => Err(error),
            }
        }
        ("command_receipt", _) => {
            let result = dispatch_command(store, suite, cmd_type, &cmd_args);
            match result {
                Ok(value) if !value.is_null() && value["client_id"] != client_id => {
                    Err(("idempotency_conflict", "Receipt client mismatch".into()))
                }
                other => other,
            }
        }
        _ => dispatch_command(store, suite, cmd_type, &cmd_args),
    };
    let completed_at = Utc::now().to_rfc3339();
    let is_transient_storage_error = matches!(&dispatch_result, Err(("storage_error", _)));
    let resp = match dispatch_result {
        Ok(mut result) => {
            let explicit_committed_rev = result.as_object_mut().and_then(|obj| obj.remove("__committed_revision")).and_then(|v| v.as_u64());
            if is_mutation {
                let next_rev = if let Some(rev) = explicit_committed_rev {
                    rev
                } else {
                    let cur = store.get_kv("app_committed_revision").ok().flatten().and_then(|v| v.as_u64()).unwrap_or(0)
                        + 1;
                    let _ = store.set_kv("app_committed_revision", &json!(cur));
                    cur
                };
                json!({
                    "protocol_version": PROTOCOL_VERSION, "client_id": client_id, "request_id": request_id, "received_at": received_at,
                    "completed_at": completed_at, "status": "committed", "committed_revision": next_rev, "result": result
                })
            } else {
                json!({
                    "protocol_version": PROTOCOL_VERSION, "client_id": client_id, "request_id": request_id, "received_at": received_at,
                    "completed_at": completed_at, "status": "committed", "result": result
                })
            }
        }
        Err(("revision_conflict", payload_str)) => {
            if let Ok(conflict_val) = serde_json::from_str::<Value>(&payload_str) {
                if conflict_val.get("scope_id").is_some() && conflict_val.get("expected_revision").is_some()
                    && conflict_val.get("actual_revision").is_some()
                {
                    json!({
                        "protocol_version": PROTOCOL_VERSION, "client_id": client_id, "request_id": request_id,
                        "received_at": received_at, "completed_at": completed_at, "status": "conflict", "conflict": conflict_val
                    })
                } else {
                    let ce = nola_types::CanonicalError::from_code("revision_conflict", payload_str.clone());
                    json!({
                        "protocol_version": PROTOCOL_VERSION,
                        "client_id": client_id,
                        "request_id": request_id,
                        "received_at": received_at,
                        "completed_at": completed_at,
                        "status": "rejected",
                        "error": daemon_error_payload_from_canonical("revision_conflict", payload_str, &ce),
                        "error_detail": ce
                    })
                }
            } else {
                let ce = nola_types::CanonicalError::from_code("revision_conflict", payload_str.clone());
                json!({
                    "protocol_version": PROTOCOL_VERSION,
                    "client_id": client_id,
                    "request_id": request_id,
                    "received_at": received_at,
                    "completed_at": completed_at,
                    "status": "rejected",
                    "error": daemon_error_payload_from_canonical("revision_conflict", payload_str, &ce),
                    "error_detail": ce
                })
            }
        }
        Err((code, msg)) => {
            let ce = nola_types::CanonicalError::from_code(code, msg.clone());
            let error = daemon_error_payload_from_canonical(code, msg, &ce);
            json!({
                "protocol_version": PROTOCOL_VERSION,
                "client_id": client_id,
                "request_id": request_id,
                "received_at": received_at,
                "completed_at": completed_at,
                "status": "rejected",
                "error": error,
                "error_detail": ce
            })
        }
    };

    if let Some(digest) = payload_digest {
        if !is_transient_storage_error {
            let mut wrapped = json!({"payload_digest": digest, "receipt": resp});
            // The loopback access token is only valid for this live tunnel.
            // Keep it out of SQLite and resolve retries from the active tunnel.
            if cmd_type == "relay_client_start" && resp["result"]["tunnel_id"].is_string() {
                wrapped["relay_client_tunnel"] = resp["result"]["tunnel_id"].clone();
                if let Some(receipt) = wrapped["receipt"].as_object_mut() {
                    receipt.remove("result");
                }
            }
            // Replaying a command receipt must never re-authorize the physical call.
            if cmd_type == "auxiliary_invocation" && resp["result"]["dispatch_permitted"] == true {
                wrapped["receipt"]["result"]["dispatch_permitted"] = json!(false);
            }
            let _ = store.set_kv(&format!("cmd_receipt:{request_id}"), &wrapped);
        }
    }
    resp
}

fn daemon_error_payload_from_canonical(code: &str, msg: String, ce: &nola_types::CanonicalError) -> Value {
    let recoverable = ce.retryable || matches!(code, "storage_error" | "conversation_busy");
    json!({
        "code": ce.code, "message": msg, "recoverable": recoverable, "schema_version": ce.schema_version, "category": ce.category,
        "retryable": ce.retryable, "recovery_action": ce.recovery_action, "user_message": ce.user_message
    })
}

pub(crate) fn daemon_error_payload(code: &str, message: impl Into<String>) -> Value {
    let msg = message.into(); let ce = nola_types::CanonicalError::from_code(code, msg.clone());
    daemon_error_payload_from_canonical(code, msg, &ce)
}

/// Partial updates retain the stored identity and creation time. Secrets are
/// passed separately to the vault, never merged into the persisted definition.
fn tool_definition<T: serde::Serialize + serde::de::DeserializeOwned>(
    payload: &Value,
    existing: Option<T>,
    kind: &str,
) -> Result<T, (&'static str, String)> {
    let patch = payload.as_object().ok_or(("invalid_params", format!("invalid {kind} payload")))?;
    let mut value = match existing {
        Some(item) => serde_json::to_value(item).map_err(|e| ("internal_error", e.to_string()))?,
        None => json!({"id": payload.str_or(&["id"], "")}),
    };
    if let Some(base) = value.as_object_mut() {
        for (key, field) in patch {
            if !matches!(key.as_str(), "id" | "type" | "secret" | "api_key" | "token" | "builtin_preset" | "created_at_ms") {
                base.insert(key.clone(), field.clone());
            }
        }
    }
    serde_json::from_value(value).map_err(|e| ("invalid_params", format!("invalid {kind} payload: {e}")))
}

fn unpack_mobile_task_args(args: &Value) -> (&Value, &Value, &Value, &Value) {
    let input = args.get("input").unwrap_or(args);
    let req = input.get("request").unwrap_or(input);
    let payload = req.get("payload").unwrap_or(req);
    let tool_input = payload.val_any(&["input", "arguments"]).unwrap_or(payload);
    (input, req, payload, tool_input)
}

fn default_mobile_child_config() -> Value {
    json!({ "tools": [], "host_catalog": {"host_id": "mobile-device"}, "context_window": {
    "context_window_tokens": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS, "reserved_output_tokens": 4_096 }, "turn_identity": {} })
}

fn i64_loose(v: Option<&Value>) -> Option<i64> { v.and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f as i64))) }

fn owner_triplet(root: &Value) -> (&str, &str, &str) {
    (
        root.str_or(&["conversation_id", "conversationID"], ""),
        root.str_or(&["message_id", "messageID"], ""),
        root.str_or(&["part_id", "partID"], ""),
    )
}

fn load_content_upload<'a>(
    store: &Store,
    input: &'a Value,
    args: &'a Value,
    allow_id_alias: bool,
) -> Result<(&'a str, Value), (&'static str, String)> {
    let keys: &[&str] = if allow_id_alias { &["upload_id", "id"] } else { &["upload_id"] };
    let upload_id = pick_str(&[input, args], keys).ok_or(("invalid_argument", "missing 'upload_id'".into()))?;
    let u = store.get_kv(&format!("content_upload:{upload_id}")).storage_err()?
        .ok_or(("not_found", format!("content upload '{upload_id}' not found")))?;
    if let Some(req_owner) = input.get("owner") {
        if u.get("owner") != Some(req_owner) {
            return Err(("conflict", format!("content upload '{upload_id}' owner mismatch")));
        }
    }
    Ok((upload_id, u))
}

fn upload_progress_json(upload_id: &str, u: &Value) -> Value {
    json!({
        "upload_id": upload_id,
        "owner": u.get("owner").cloned().unwrap_or(Value::Null),
        "state": u.str_or(&["state"], "receiving"),
        "committed_utf8_bytes": u.u64_any(&["committed_utf8_bytes", "bytes_received"]).unwrap_or(0),
        "expected_utf8_bytes": u.u64_any(&["expected_utf8_bytes", "total_bytes"]).unwrap_or(0)
    })
}

fn check_conversation_revision(store: &Store, id: &str, expected: Option<i64>) -> Result<i64, (&'static str, String)> {
    let meta = store.kv_opt(&crate::web_api::session_meta_key(id)).unwrap_or_else(|| json!({"revision": 1}));
    let rev = crate::web_api::session_revision(&meta);
    if let Some(exp) = expected.filter(|&e| e != rev) {
        return Err((
            "revision_conflict",
            json!({"scope_id": format!("conversation:{id}"), "expected_revision": exp, "actual_revision": rev}).to_string(),
        ));
    }
    Ok(rev)
}

fn stored_event_role(ev: &nola_store::StoredEvent) -> &str {
    ev.payload.str_any(&["role"]).unwrap_or(match ev.kind.as_str() {
        "user_message" | "chat_user" | "messaging_inbound" => "user",
        "tool_result" => "tool",
        _ => "assistant",
    })
}

fn to_json_val<T: serde::Serialize>(v: &T) -> Result<Value, (&'static str, String)> {
    serde_json::to_value(v).map_err(|e| ("internal_error", e.to_string()))
}

fn req_conv(args: &Value) -> Result<&str, (&'static str, String)> {
    args.req_str(&["conversation_id", "id"], "invalid_argument", "missing conversation_id")
}

fn req_conv_param(args: &Value) -> Result<&str, (&'static str, String)> {
    args.req_str_non_empty(&["conversation_id", "session_id", "id"], "invalid_params", "missing conversation_id")
}

fn queue_target(args: &Value) -> Result<Option<&str>, (&'static str, String)> {
    match args.get("expected_run_id") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(run_id)) => Ok(Some(run_id)),
        _ => Err(("invalid_params", "invalid expected_run_id".to_owned())),
    }
}

/// Copies a conversation up to `through`. Without a title the copy is numbered,
/// so that two copies of one conversation stay apart in every language.
pub(crate) fn fork_conversation(
    store: &Store, id: &str, through: Option<HistoryBoundary<'_>>, title: &str,
) -> Result<Session, (&'static str, String)> {
    let parent = store.get_session(id).storage_err()?.ok_or(("not_found", format!("conversation '{id}' not found")))?;
    let title = if title.trim().is_empty() {
        let name = parent.title.trim_end();
        let base = name.strip_suffix(')').and_then(|rest| rest.rsplit_once(" (")).filter(|(_, n)| n.parse::<u32>().is_ok()).map_or(name, |(base, _)| base);
        let taken: std::collections::HashSet<String> = store.list_root_sessions(500).storage_err()?.into_iter().map(|s| s.title).collect();
        (2..).map(|n| format!("{base} ({n})")).find(|t| !taken.contains(t)).unwrap_or_else(|| base.to_owned())
    } else { title.trim().to_owned() };
    let ts = now_ms();
    let copy = Session {
        id: new_id(), title, workspace_root: parent.workspace_root,
        model_connection: parent.model_connection, model_id: parent.model_id, created_at_ms: ts, updated_at_ms: ts,
    };
    store.branch_session(id, &copy, through)
        .map_err(|e| (if e.is_missing_row() { "not_found" } else { "storage_error" }, e.to_string()))?;
    Ok(copy)
}

fn parse_json_or_val(v: &Value) -> Option<Value> {
    if let Some(s) = v.as_str() { serde_json::from_str::<Value>(s).ok() } else { Some(v.clone()) }
}

fn daemon_list_records<T: serde::de::DeserializeOwned>(suite: &ModulesSuite, kind: &str) -> Result<Vec<T>, (&'static str, String)> {
    suite.list_records(kind).storage_err()
}

fn daemon_get_record<T: serde::de::DeserializeOwned>(suite: &ModulesSuite, kind: &str, id: &str) -> Result<Option<T>, (&'static str, String)> {
    suite.get_record(kind, id).storage_err()
}

fn daemon_upsert_record<T: serde::Serialize>(suite: &ModulesSuite, kind: &str, id: &str, rec: &T) -> Result<(), (&'static str, String)> {
    suite.upsert_record(kind, id, rec).storage_err()
}

fn daemon_delete_record(suite: &ModulesSuite, kind: &str, id: &str) -> Result<bool, (&'static str, String)> {
    suite.delete_record(kind, id).storage_err()
}

fn invalidate_conv_and_list(store: &Store, id: &str, rev: i64) {
    let ev = json!({"type": "invalidate_projection", "revision": rev});
    append_projection_event(store, id, ev.clone());
    append_projection_event(store, "__conversations__", ev);
}

// In unoptimized builds a single match reserves stack space for temporaries in
// every arm, including the JSON builders for hundreds of unrelated commands.
// Keep the command table visible to generate_command_contract.py, but give
// each handler its own stack frame on small mobile worker threads.
macro_rules! dispatch_handlers {
    ($command:expr, $($name:pat => $handler:expr),+ $(,)?) => {
        match $command {
            $($name => {
                let execute = || -> Result<Value, (&'static str, String)> { $handler };
                execute()
            }),+
        }
    };
}

/// The language the client asks for. Without one, a list holds no words of its own.
fn reader_locale(args: &Value) -> Option<crate::tui::i18n::TuiLocale> {
    args.str_non_empty(&["locale"]).map(crate::tui::i18n::TuiLocale::from_lang_str)
}

/// Why an action on dispatched work was refused, in the language of the person who asked for it.
fn orchestration_error(args: &Value, reason: String) -> (&'static str, String) {
    let code = if reason.ends_with("not found") { "not_found" } else { "orchestration_error" };
    (code, crate::reasons::explain(&reason, crate::continuity::locale(args.str_non_empty(&["locale"]))))
}

pub fn dispatch_command(store: &Store, suite: &ModulesSuite, cmd_type: &str, args: &Value) -> Result<Value, (&'static str, String)> {
    struct ReadCacheInvalidator(Option<u64>);
    impl Drop for ReadCacheInvalidator {
        fn drop(&mut self) { if let Some(id) = self.0 { crate::web_api::invalidate_read_caches(id); } }
    }
    let _read_cache_guard = ReadCacheInvalidator(is_mutating_command(cmd_type, args).then(|| store.instance_id()));
    if _read_cache_guard.0.is_some() {
        crate::continuity::guard_command(store, cmd_type, args)?;
    }
    crate::execution_backends::ensure_external_expert_runner_registered();
    dispatch_handlers! { cmd_type,
        "health" => Ok(json!({"ok": true, "version": env!("CARGO_PKG_VERSION"), "protocol_version": PROTOCOL_VERSION})),
        "command_receipt" => {
            let rid = args.str_or(&["request_id"], "");
            Ok(store.get_kv(&format!("cmd_receipt:{rid}")).storage_err()?.map(|v| materialize_receipt(store, &v)).unwrap_or(Value::Null))
        },
        "projection_snapshot" => dispatch_projection_snapshot(store, suite, args),
        "conversation_handoff_status" | "conversation_handoff"
        | "conversation_transcript" | "conversation_side_question" | "conversation_side_question_promote" => {
            crate::continuity::dispatch(store, &suite.workspace_root, cmd_type, args)
        },
        "conversation_runtime_snapshot" => {
            let rt = crate::shared_conversation_runtime();
            let locale = args.str_non_empty(&["locale"]).map(|name| crate::continuity::locale(Some(name)));
            let snapshot = crate::runtime_state::try_hydrated_conversation_snapshot(store, &rt, req_conv_param(args)?, locale)
                .storage_err()?;
            to_json_val(&snapshot)
        },
        "conversation_control_get" => {
            let conv_id = resolve_canonical_session_id(store, req_conv_param(args)?);
            to_json_val(&crate::runtime_state::load_conversation_control_state(store, &conv_id))
        },
        "slash_commands_list" => {
            let locale = args.str_non_empty(&["locale"]);
            let running = args.bool_any(&["running"]).unwrap_or(false);
            Ok(crate::slash_commands::list_slash_commands(locale, running))
        },
        "slash_command_execute" => {
            let conv_id = args.str_non_empty(&["conversation_id", "conversationId"]);
            let input = args.str_non_empty(&["input", "command", "text"]).ok_or(("invalid_request", "missing input".to_string()))?;
            let locale = args.str_non_empty(&["locale"]);
            crate::slash_commands::execute_slash_command(store, suite, conv_id, input, locale)
        },
        "model_presets_list" => Ok(json!({"presets": crate::web_api::canonical_model_provider_presets()})),
        "execution_backends_list" => {
            crate::execution_backends::hydrate_external_provider_env_policies(store);
            let with_usage = args.bool_any(&["with_usage", "withUsage", "include_usage", "includeUsage"]).unwrap_or(false);
            let force_refresh = args.bool_any(&["refresh", "force"]).unwrap_or(false);
            let backends = crate::execution_backends::apply_external_agents_policy(
                store,
                crate::execution_backends::inventory_with_usage_refresh(force_refresh, with_usage),
            );
            Ok(json!({"backends": backends}))
        },
        "execution_backends_usage" => {
            crate::execution_backends::hydrate_external_provider_env_policies(store);
            let force_refresh = args.bool_any(&["refresh", "force"]).unwrap_or(false);
            let backends = crate::execution_backends::apply_external_agents_policy(
                store,
                crate::execution_backends::with_saved_choices(
                    crate::execution_backends::query_usage(args.str_non_empty(&["backend_id", "id"]), force_refresh),
                ),
            );
            Ok(json!({"backends": backends}))
        },
        "external_terminal_snapshot" => {
            let conv_id = args.req_str(&["conversation_id", "conversationId", "id"], "invalid_argument", "missing conversation_id")?;
            Ok(crate::external_pty::for_store(store, conv_id).snapshot())
        },
        "external_terminal_takeover" => {
            let conv_id = args.req_str(&["conversation_id", "conversationId", "id"], "invalid_argument", "missing conversation_id")?;
            let backend = args.req_str(&["backend", "execution_backend", "executionBackend"], "invalid_argument", "missing backend")?;
            let ws = args.str_non_empty(&["workspace", "workspace_root"]).map(std::path::PathBuf::from);
            let cols = args.u64_any(&["cols"]).unwrap_or(120).clamp(40, 300) as u16;
            let rows = args.u64_any(&["rows"]).unwrap_or(32).clamp(12, 120) as u16;
            crate::external_pty::takeover_external_pty(store, conv_id, backend, ws.as_deref(), cols, rows)
        },
        "external_terminal_input" => {
            let conv_id = args.req_str(&["conversation_id", "conversationId", "id"], "invalid_argument", "missing conversation_id")?;
            let input = args.str_any(&["input", "text", "data"]).ok_or(("invalid_argument", "missing input".to_string()))?;
            crate::external_pty::for_store(store, conv_id).write(input)
        },
        "external_terminal_resize" => {
            let conv_id = args.req_str(&["conversation_id", "conversationId", "id"], "invalid_argument", "missing conversation_id")?;
            let cols = args.u64_any(&["cols"]).unwrap_or(120).clamp(40, 300) as u16;
            let rows = args.u64_any(&["rows"]).unwrap_or(32).clamp(12, 120) as u16;
            crate::external_pty::for_store(store, conv_id).resize(cols, rows)
        },
        "external_terminal_stop" => {
            let conv_id = args.req_str(&["conversation_id", "conversationId", "id"], "invalid_argument", "missing conversation_id")?;
            crate::external_pty::for_store(store, conv_id).stop()
        },
        "worktree_fanout_create" => {
            let parent_id = args.str_non_empty(&["parent_conversation_id", "conversation_id"]);
            let repo_root = args.str_non_empty(&["repo_root", "workspace_root"])
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| suite.workspace_root.clone());
            let prompt = args.str_or(&["prompt"], "");
            let targets: Vec<crate::worktree_fanout::FanoutTargetInput> = args
                .get("targets")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|e| ("invalid_params", format!("invalid fanout targets: {e}")))?
                .unwrap_or_default();
            crate::worktree_fanout::create_worktree_fanout(store, parent_id, &repo_root, prompt, targets)
        },
        "worktree_fanout_list" => {
            let parent_id = args.str_non_empty(&["parent_conversation_id", "conversation_id"]);
            Ok(crate::worktree_fanout::list_worktree_fanouts(store, parent_id))
        },
        "worktree_fanout_status" => {
            let fanout_id = args.req_str(&["fanout_id", "id"], "invalid_argument", "missing fanout_id")?;
            crate::worktree_fanout::get_worktree_fanout_status(store, fanout_id)
        },
        "worktree_fanout_cleanup" => {
            let fanout_id = args.req_str(&["fanout_id", "id"], "invalid_argument", "missing fanout_id")?;
            let keep = args.str_non_empty(&["keep_conversation_id", "keepConversationId"]);
            crate::worktree_fanout::cleanup_worktree_fanout(store, fanout_id, keep)
        },
        "bots_list" => {
            let mobile_only = args.bool_any(&["mobile_only", "mobileOnly", "mobile_client", "mobileClient"]).unwrap_or(false);
            let tag = args.str_non_empty(&["tag"]);
            let bots = nola_modules::bots::try_list_bots_filtered(store, mobile_only, tag).storage_err()?;
            let bots = crate::model_control::routing::bot_views(store, &bots, args["web_client"] == true);
            Ok(json!({ "bots": bots }))
        },
        "bot_capability_catalog" => crate::bot_conversation::catalog(store, suite, args),
        "relay_status" => crate::relay::cmd_relay_status(store, None),
        "relay_configure" => crate::relay::cmd_relay_configure(store, args),
        "relay_pair_create" => crate::relay::cmd_relay_pair_create(store, args),
        "relay_pair_revoke" => crate::relay::cmd_relay_pair_revoke(store, args),
        "relay_client_start" => crate::relay::start_client(Some(store), args),
        "relay_client_stop" => crate::relay::stop_client(Some(store), args),
        "bot_context_get" => {
            let raw = args.req_str(&["conversation_id"], "invalid_argument", "missing conversation_id")?;
            crate::bot_conversation::latest(store, raw, args.bool_any(&["mobile_client", "mobileClient"]).unwrap_or(false))
        },
        "bot_get" => {
            let bot_id = args.req_str(&["bot_id", "botId", "id"], "invalid_argument", "missing bot_id")?;
            let mobile_client = args.bool_any(&["mobile_client", "mobileClient"]).unwrap_or(false);
            let (mut bot, bots_root) = requested_bot(store, suite, bot_id, mobile_client)?;
            let ws = nola_modules::bots::existing_bot_workspace(&bots_root, &bot)
                .map_err(|e| ("io_error", e))?;
            bot.workspace_path = ws.to_string_lossy().into_owned();
            let docs = nola_modules::bots::try_read_bot_workspace_docs(&ws).map_err(|e| ("io_error", e))?;
            let (conversation_count, recent_conversations) =
                crate::bot_conversation::recent_sessions(store, &bot.id).storage_err()?;
            let view = crate::model_control::routing::bot_views(store, std::slice::from_ref(&bot), args["web_client"] == true).remove(0);
            Ok(json!({
                "bot": view,
                "docs": docs,
                "conversation_count": conversation_count,
                "recent_conversations": recent_conversations,
            }))
        },
        "bot_upsert" => {
            let bots_root = nola_modules::bots::default_bots_root(
                suite.user_home.as_deref(),
                &suite.workspace_root,
            );
            let id = args
                .str_non_empty(&["id", "bot_id", "botId"])
                .map(str::to_string)
                .unwrap_or_else(|| format!("bot-{}", nola_types::new_id()));
            let existing = nola_modules::bots::try_get_bot(store, &id).storage_err()?;
            if let Some(raw) = args.get("expected_updated_at_ms") {
                let revision = raw.as_i64().filter(|v| *v >= 0)
                    .ok_or_else(|| ("invalid_argument", "invalid expected_updated_at_ms".into()))?;
                if existing.as_ref().map(|b| b.updated_at_ms) != Some(revision) {
                    return Err(("revision_conflict", "bot_settings_changed".into()));
                }
            }
            let name = args
                .str_non_empty(&["name"])
                .map(str::to_string)
                .or_else(|| existing.as_ref().map(|b| b.name.clone()))
                .ok_or(("invalid_argument", "missing bot name".to_string()))?;
            let description = args
                .get("description")
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .or_else(|| existing.as_ref().map(|b| b.description.clone()))
                .unwrap_or_default();
            let avatar_color = if args.get("avatar_color").is_some()
                || args.get("avatarColor").is_some()
                || args.get("color").is_some()
            {
                args.str_non_empty(&["avatar_color", "avatarColor", "color"]).map(str::to_string)
            } else {
                existing.as_ref().and_then(|b| b.avatar_color.clone())
            };
            let avatar_image = if args.get("avatar_image").is_some() || args.get("avatarImage").is_some() {
                args.str_non_empty(&["avatar_image", "avatarImage"]).map(str::to_string)
            } else {
                existing.as_ref().and_then(|b| b.avatar_image.clone())
            };
            let workspace_path = args
                .str_non_empty(&["workspace_path", "workspacePath"])
                .map(str::to_string)
                .or_else(|| existing.as_ref().map(|b| b.workspace_path.clone()))
                .unwrap_or_default();
            let execution_backend = if args.get("execution_backend").is_some() || args.get("executionBackend").is_some() {
                args.str_non_empty(&["execution_backend", "executionBackend"]).map(str::to_string)
            } else {
                existing.as_ref().and_then(|b| b.execution_backend.clone())
            };
            let model_override = if args.get("model_override").is_some() || args.get("modelOverride").is_some() {
                args.str_non_empty(&["model_override", "modelOverride"]).map(str::to_string)
            } else {
                existing.as_ref().and_then(|b| b.model_override.clone())
            };
            let reasoning_effort = if args.get("reasoning_effort").is_some() || args.get("reasoningEffort").is_some() {
                args.str_non_empty(&["reasoning_effort", "reasoningEffort"]).map(str::to_string)
            } else {
                existing.as_ref().and_then(|b| b.reasoning_effort.clone())
            };
            let permission_profile = match args.get("permission_profile").or_else(|| args.get("permissionProfile")) {
                Some(Value::String(value)) => Some(value.trim()).filter(|s| !s.is_empty()).map(str::to_string),
                Some(Value::Null) => None,
                Some(_) => return Err(("invalid_argument", "invalid permission profile".into())),
                None => existing.as_ref().and_then(|b| b.permission_profile.clone()),
            };
            let enabled = args
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or_else(|| existing.as_ref().map(|b| b.enabled).unwrap_or(true));
            let mobile_accessible = args
                .bool_any(&["mobile_accessible", "mobileAccessible"])
                .unwrap_or_else(|| existing.as_ref().map(|b| b.mobile_accessible).unwrap_or(false));
            let tags = if let Some(arr) = args.get("tags").and_then(|v| v.as_array()) {
                arr.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
            } else {
                existing.as_ref().map(|b| b.tags.clone()).unwrap_or_default()
            };

            let mut capabilities = existing.as_ref().map(|b| b.capabilities.clone()).unwrap_or_default();
            if let Some(patch) = args.get("capabilities") {
                let invalid = || ("invalid_argument", "invalid_bot_capabilities".to_string());
                let mut merged = json!(capabilities);
                for (key, value) in patch.as_object().ok_or_else(invalid)? {
                    if !value.is_null() && !value.as_array().is_some_and(|ids| ids.len() <= 4096 &&
                        ids.iter().all(|id| id.as_str().is_some_and(|s| !s.is_empty() && s.trim() == s && s.len() <= 1024))) {
                        return Err(invalid());
                    }
                    merged[key] = value.clone();
                }
                capabilities = serde_json::from_value(merged).map_err(|_| invalid())?;
            }
            let model_override = if crate::execution_backends::is_external_backend(execution_backend.as_deref()) { model_override }
                else { model_override.map(|model| crate::conversation_model::Selections::default().web_id(store, &model)) };
            let record = nola_modules::bots::BotRecord {
                capabilities,
                id,
                name,
                description,
                avatar_color,
                avatar_image,
                workspace_path,
                execution_backend,
                model_override,
                reasoning_effort,
                permission_profile,
                enabled,
                mobile_accessible,
                tags,
                created_at_ms: existing.as_ref().map(|b| b.created_at_ms).unwrap_or(0),
                updated_at_ms: 0,
            };
            let (saved, docs) = nola_modules::bots::upsert_bot_from_snapshot(
                store, &bots_root, record, existing.as_ref(),
            ).map_err(|e| ("invalid_argument", e))?
                .ok_or_else(|| ("revision_conflict", "bot_settings_changed".into()))?;
            append_projection_event(store, "__conversations__", json!({"type": "invalidate_projection"}));
            let view = crate::model_control::routing::bot_views(store, std::slice::from_ref(&saved), args["web_client"] == true).remove(0);
            Ok(json!({ "bot": view, "docs": docs }))
        },
        "bot_delete" => {
            let bot_id = args.req_str(&["bot_id", "botId", "id"], "invalid_argument", "missing bot_id")?;
            let deleted = nola_modules::bots::delete_bot(store, bot_id)
                .map_err(|e| ("storage_error", e))?;
            if deleted {
                append_projection_event(store, "__conversations__", json!({"type": "invalidate_projection"}));
            }
            Ok(json!({ "ok": true, "deleted": deleted, "bot_id": bot_id }))
        },
        "bot_doc_read" => {
            let bot_id = args.req_str(&["bot_id", "botId", "id"], "invalid_argument", "missing bot_id")?;
            let mobile_client = args.bool_any(&["mobile_client", "mobileClient"]).unwrap_or(false);
            let doc_raw = args.req_str(&["doc", "file", "name"], "invalid_argument", "missing doc")?;
            let kind = nola_modules::bots::BotDocKind::parse(doc_raw)
                .ok_or(("invalid_argument", format!("unsupported bot doc '{doc_raw}'")))?;
            let (mut bot, bots_root) = requested_bot(store, suite, bot_id, mobile_client)?;
            let ws = nola_modules::bots::existing_bot_workspace(&bots_root, &bot)
                .map_err(|e| ("io_error", e))?;
            bot.workspace_path = ws.to_string_lossy().into_owned();
            let content = nola_modules::bots::read_bot_doc(&ws, kind)
                .map_err(|e| ("io_error", e))?;
            Ok(json!({
                "bot_id": bot.id,
                "doc": kind.filename(),
                "workspace_path": bot.workspace_path,
                "content": content,
            }))
        },
        "bot_doc_write" => {
            let bot_id = args.req_str(&["bot_id", "botId", "id"], "invalid_argument", "missing bot_id")?;
            let mobile_client = args.bool_any(&["mobile_client", "mobileClient"]).unwrap_or(false);
            let doc_raw = args.req_str(&["doc", "file", "name"], "invalid_argument", "missing doc")?;
            let kind = nola_modules::bots::BotDocKind::parse(doc_raw)
                .ok_or(("invalid_argument", format!("unsupported bot doc '{doc_raw}'")))?;
            let content = args.get("content").and_then(Value::as_str)
                .ok_or(("invalid_argument", "missing bot document content".into()))?;
            let expected = args.get("expected_content").map(|value| {
                value.as_str().ok_or(("invalid_argument", "invalid expected_content".to_string()))
            }).transpose()?;
            let (mut bot, bots_root) = requested_bot(store, suite, bot_id, mobile_client)?;
            let ws = nola_modules::bots::ensure_writable_bot_workspace(store, &bots_root, &mut bot)
                .map_err(|e| ("io_error", e))?;
            if !nola_modules::bots::compare_and_write_bot_doc(&ws, kind, content, expected)
                .map_err(|e| ("io_error", e))? {
                return Err(("revision_conflict", "bot_document_changed".into()));
            }
            Ok(json!({
                "ok": true,
                "bot_id": bot.id,
                "doc": kind.filename(),
                "workspace_path": bot.workspace_path,
            }))
        },
        "bot_conversation_create" => {
            let bot_id = args.req_str(&["bot_id", "botId", "id"], "invalid_argument", "missing bot_id")?;
            let mobile_client = args.bool_any(&["mobile_client", "mobileClient"]).unwrap_or(false);
            let (mut bot, bots_root) = requested_bot(store, suite, bot_id, mobile_client)?;
            if !bot.enabled {
                return Err(("forbidden", "bot_paused".into()));
            }
            nola_modules::bots::ensure_writable_bot_workspace(store, &bots_root, &mut bot)
                .map_err(|e| ("io_error", e))?;
            let conv_id = args
                .str_non_empty(&["conversation_id", "conversationId"])
                .map(str::to_string)
                .unwrap_or_else(nola_types::new_id);
            let now = nola_types::now_ms();
            let title = args
                .str_non_empty(&["title"])
                .map(str::to_string)
                .unwrap_or_else(|| bot.name.clone());
            let session = nola_types::Session {
                id: conv_id.clone(),
                title: title.clone(),
                workspace_root: bot.workspace_path.clone(),
                model_connection: None,
                model_id: None,
                created_at_ms: now,
                updated_at_ms: now,
            };
            let meta = json!({
                "title": title,
                "titleSource": "bot_default",
                "botId": bot.id,
                "bot_id": bot.id,
                "botName": bot.name,
                "botAvatarColor": bot.avatar_color,
                "botAvatarImage": bot.avatar_image,
                "workspaceRoot": bot.workspace_path,
                "revision": 1,
                "configurationRevision": 1,
            });
            let mut settings = json!({
                "botId": bot.id,
                "botName": bot.name,
                "botAvatarColor": bot.avatar_color,
                "botAvatarImage": bot.avatar_image,
            });
            if let Some(ref backend) = bot.execution_backend {
                settings["executionBackend"] = json!(backend);
            }
            if let Some(ref model) = bot.model_override {
                settings["botModelOverride"] = json!(model);
            }
            if let Some(ref effort) = bot.reasoning_effort {
                settings["botReasoningEffort"] = json!(effort);
                settings["reasoningEffort"] = json!(effort);
            }
            if let Some(ref perm) = bot.permission_profile {
                settings["botPermissionProfile"] = json!(perm);
                settings["permissionModeRawValue"] = json!(perm);
                settings["permissionProfile"] = json!(perm);
            }
            // A repeated mobile tap must not rebind an existing conversation.
            let created = store.with_write_tx(|tx| {
                if crate::runtime_state::session_in_snapshot(&tx.snapshot(), &conv_id)?.is_some()
                    || tx.conversation_deleted(&conv_id)?
                {
                    return Ok(Some(false));
                }
                if tx.get_module_record::<nola_modules::bots::BotRecord>(
                    nola_modules::bots::KIND_BOT, bot_id,
                )?.as_ref() != Some(&bot) {
                    return Ok(None);
                }
                tx.upsert_session(&session)?;
                tx.set_kv(&crate::web_api::session_meta_key(&conv_id), &meta)?;
                tx.set_kv(&format!("conv_settings:{conv_id}"), &settings)?;
                Ok(Some(true))
            }).storage_err()?.ok_or_else(|| ("revision_conflict", "bot_settings_changed".into()))?;
            if !created { return Err(("conflict", "Conversation id is already in use or retired".into())); }
            Ok(json!({
                "conversation_id": conv_id,
                "conversationId": conv_id,
                "title": title,
                "bot": bot,
                "workspace_root": bot.workspace_path,
                "workspaceRoot": bot.workspace_path,
            }))
        },
        "chatgpt_plan_status" | "chatgpt_plan_action" => {
            let (action, body) = if cmd_type == "chatgpt_plan_status" {
                ("status", json!({}))
            } else {
                let action = args.str_non_empty(&["action"]).ok_or(("invalid_request", "missing action".to_string()))?;
                (action, args.get("body").cloned().unwrap_or_else(|| json!(args)))
            };
            let (status, payload) = crate::model_control::chatgpt_plan::handle(store, action, &body);
            if status >= 400 { Err(("invalid_request", payload.str_or(&["error"], "chatgpt_plan_error").to_string())) } else { Ok(payload) }
        },
        "notifications_list" => {
            let req_locale = args.str_non_empty(&["locale"]);
            let tier_filter = args.str_non_empty(&["tier"]).and_then(|t| match t {
                "critical" => Some(nola_modules::NotificationTier::Critical),
                "actionable" => Some(nola_modules::NotificationTier::Actionable),
                "digest" => Some(nola_modules::NotificationTier::Digest),
                _ => None,
            });
            let (items, unread_count) = nola_modules::list_notifications(
                store, req_locale, args.bool_any(&["unread_only", "unreadOnly"]).unwrap_or(false),
                tier_filter, args.u64_any(&["limit"]).unwrap_or(50) as usize,
            ).storage_err()?;
            let preferences = nola_modules::load_notification_preferences(store).storage_err()?;
            Ok(json!({"ok": true, "locale": nola_modules::normalize_locale(req_locale), "unread_count": unread_count, "items": items, "preferences": preferences}))
        },
        "notifications_preferences_get" => Ok(json!({"ok": true, "preferences": nola_modules::load_notification_preferences(store).storage_err()?})),
        "notifications_preferences_patch" => Ok(json!({"ok": true, "preferences": nola_modules::patch_notification_preferences(store, args.get("patch").unwrap_or(args)).storage_err()?})),
        "notifications_mark_read" => {
            let updated = nola_modules::mark_notifications_read(
                store, args.str_non_empty(&["id", "notification_id"]),
                args.str_non_empty(&["conversation_id", "conversationId"]),
                args.bool_any(&["all"]).unwrap_or(false),
            ).storage_err()?;
            Ok(json!({"ok": true, "updated": updated}))
        },
        "notifications_delete" => {
            let id = args.req_str_non_empty(&["id", "notification_id"], "invalid_params", "missing id")?;
            Ok(json!({"ok": true, "deleted": nola_modules::delete_notification(store, id).storage_err()?, "id": id}))
        },
        "notifications_clear" => Ok(json!({"ok": true, "deleted": nola_modules::clear_notifications(store).storage_err()?})),
        "notifications_report_focus" => {
            let active = args.str_non_empty(&["active_conversation_id", "activeConversationId", "conversation_id"]).map(ToString::to_string);
            let focus = nola_modules::report_client_focus(store, args.bool_any(&["app_focused", "appFocused"]).unwrap_or(true), active).storage_err()?;
            Ok(json!({"ok": true, "focus": focus}))
        },
        "orchestration_list" => Ok(json!({
            "ok": true,
            "runs": crate::orchestrator::ExternalAgentOrchestrator::global().list_runs(store, crate::orchestrator::RunScope {
                conversation: args.str_non_empty(&["conversation_id", "conversationId"]),
                workspace: args.str_non_empty(&["workspace_root", "workspaceRoot"]).map(std::path::Path::new),
            }, crate::continuity::locale(args.str_non_empty(&["locale"])))
        })),
        "orchestration_get" => {
            let id = args.req_str_non_empty(&["run_id", "runId", "id"], "invalid_params", "missing run_id")?;
            crate::orchestrator::ExternalAgentOrchestrator::global().get_run_detail(store, id, crate::continuity::locale(args.str_non_empty(&["locale"])))
                .ok_or_else(|| ("orchestration_run_not_found", format!("orchestration run '{id}' not found")))
        },
        "orchestration_create" => {
            let title = args.str_or(&["title"], "External Agent Orchestration").to_string();
            let conversation_id = args.str_non_empty(&["conversation_id", "conversationId"]).map(ToString::to_string);
            let merge_policy = crate::orchestrator::MergePolicy::parse(args.str_any(&["merge_policy", "mergePolicy"]));
            let Some(raw_items) = args.arr_any(&["items", "work_items", "workItems"]) else {
                return Err(("missing_work_items", "missing work_items".to_string()));
            };
            let specs: Vec<crate::orchestrator::WorkItemSpec> = raw_items.iter().map(|v| serde_json::from_value(v.clone()))
                .collect::<Result<_, _>>().map_err(|e| ("invalid_work_items", format!("invalid work items: {e}")))?;
            let workspace_root = args.str_non_empty(&["workspace_root", "workspaceRoot"]).map(std::path::PathBuf::from)
                .or_else(|| std::env::current_dir().ok()).unwrap_or_else(|| std::path::PathBuf::from("."));
            let (run, items) = crate::orchestrator::ExternalAgentOrchestrator::global()
                .create_and_start_run(store, title, conversation_id, workspace_root, merge_policy, specs)
                .map_err(|e| ("invalid_work_items", crate::reasons::explain(&e, crate::continuity::locale(args.str_non_empty(&["locale"])))))?;
            let unseen = crate::orchestrator::uncommitted_files_for(&run, &items);
            Ok(json!({"ok": true, "run": run, "work_items": items, "uncommitted_files": unseen}))
        },
        "orchestration_followup" => {
            let work_id = args.req_str_non_empty(&["work_id", "workId", "id"], "invalid_params", "missing work_id")?;
            let prompt = args.req_str_non_empty(&["prompt", "message"], "missing_prompt", "missing prompt")?;
            let item = crate::orchestrator::ExternalAgentOrchestrator::global().send_followup(store, work_id, prompt)
                .map_err(|e| orchestration_error(args, e))?;
            Ok(json!({"ok": true, "work_item": item}))
        },
        "orchestration_cancel" => {
            let id = args.req_str_non_empty(&["run_id", "runId", "id"], "invalid_params", "missing run_id")?;
            crate::orchestrator::ExternalAgentOrchestrator::global().cancel_run(store, id).map_err(|e| orchestration_error(args, e))
        },
        "orchestration_diff" | "orchestration_merge" | "orchestration_discard" => {
            let id = args.req_str_non_empty(&["work_id", "workId", "id"], "invalid_params", "missing work_id")?;
            let orchestrator = crate::orchestrator::ExternalAgentOrchestrator::global();
            match cmd_type {
                "orchestration_diff" => orchestrator.inspect_work_diff(store, id).map(|report| {
                    let mut shown = json!(report);
                    shown["files"] = json!(crate::change_list::files_with_status(&report.diff_patch, &report.git_status, crate::continuity::locale(args.str_non_empty(&["locale"]))));
                    shown
                }),
                "orchestration_merge" => orchestrator.merge_work_branch(store, id).map(|item| json!({"ok": true, "work_item": item})),
                _ => orchestrator.discard_work_branch(store, id).map(|item| json!({"ok": true, "work_item": item})),
            }.map_err(|e| orchestration_error(args, e))
        },
        "conversation_control_patch" => {
            let rt = crate::shared_conversation_runtime();
            let conv_id = resolve_canonical_session_id(store, req_conv_param(args)?);
            crate::runtime_state::patch_control_ack(store, &rt, &conv_id, args.get("patch").unwrap_or(args))?;
            let locale = args.str_non_empty(&["locale"]).map(|name| crate::continuity::locale(Some(name)));
            to_json_val(&crate::runtime_state::hydrated_conversation_snapshot(store, &rt, &conv_id, locale))
        },
        "conversation_queue_admission" => {
            let rt = crate::shared_conversation_runtime();
            let id = resolve_canonical_session_id(store, req_conv_param(args)?);
            let item = args.req_str_non_empty(&["queued_message_id"], "invalid_params", "missing queued_message_id")?;
            let submission = args.req_str_non_empty(&["submission_id"], "invalid_params", "missing submission_id")?;
            let action = args.req_str_non_empty(&["action"], "invalid_params", "missing action")?;
            if submission.len() > 128 { return Err(("invalid_params", "invalid submission_id".to_string())); }
            let list = crate::runtime_state::queue::Queue::new(store, &rt, &id).runner(item, submission, action, args.str_or(&["content"], ""))
                .map_err(|code| (code, code.to_owned()))?;
            Ok(json!({"ok": true, "removed": action == "commit", "queued_messages": list}))
        },
        "conversation_queue_enqueue" => {
            let rt = crate::shared_conversation_runtime();
            let conv_id = resolve_canonical_session_id(store, req_conv_param(args)?);
            let content = args.req_str_non_empty(&["content", "text", "message"], "invalid_params", "missing content")?;
            let mode = args.str_or(&["mode"], "queue");
            match crate::runtime_state::queue::Queue::new(store, &rt, &conv_id).enqueue(content, mode, queue_target(args)?) {
                Ok((item, queued_messages, cancelled_active)) => Ok(json!({
                    "ok": true, "item": item, "queued_messages": queued_messages, "cancelled_active": cancelled_active
                })),
                Err(code) => Err((code, code.to_string())),
            }
        },
        "conversation_queue_steer_now" => {
            let rt = crate::shared_conversation_runtime();
            let conv_id = resolve_canonical_session_id(store, req_conv_param(args)?);
            let item_id = args.req_str_non_empty(&["item_id", "itemId", "id"], "invalid_params", "missing item_id")?;
            match crate::runtime_state::queue::Queue::new(store, &rt, &conv_id).steer(item_id, queue_target(args)?) {
                Ok((item, queued_messages, cancelled_active)) => Ok(json!({
                    "ok": true, "item": item, "queued_messages": queued_messages, "cancelled_active": cancelled_active
                })),
                Err("not_found") => Err(("not_found", format!("queued message '{item_id}' not found"))),
                Err(code) => Err((code, code.to_owned())),
            }
        },
        "conversation_queue_remove" => {
            let rt = crate::shared_conversation_runtime();
            let conv_id = resolve_canonical_session_id(store, req_conv_param(args)?);
            let item_id = args.req_str_non_empty(&["item_id", "itemId", "id"], "invalid_params", "missing item_id")?;
            let (removed, queued_messages) = crate::runtime_state::queue::Queue::new(store, &rt, &conv_id).remove(item_id)
                .map_err(|code| (code, code.to_owned()))?;
            Ok(json!({ "ok": true, "removed": removed, "queued_messages": queued_messages }))
        },
        "conversation_queue_pop" => {
            let rt = crate::shared_conversation_runtime();
            let conv_id = resolve_canonical_session_id(store, req_conv_param(args)?);
            let (item, queued_messages) = crate::runtime_state::queue::Queue::new(store, &rt, &conv_id).pop()
                .map_err(|code| (code, code.to_owned()))?;
            Ok(json!({ "ok": true, "item": item, "queued_messages": queued_messages }))
        },
        "custom_tools_list" => Ok(json!({"ok": true, "tools": nola_modules::custom_tools::list_custom_tools(store).storage_err()?})),
        "plugin_pages_list" => Ok(json!({"ok": true, "pages": nola_modules::list_plugin_pages(store, &suite.workspace_root)})),
        "plugin_model_providers_list" => Ok(json!({
            "ok": true, "providers": nola_modules::list_plugin_model_providers(store, &suite.workspace_root)
        })),
        "runtime_environments_list" => {
            crate::execution_backends::hydrate_external_provider_env_policies(store);
            let mut summary = nola_tools::RuntimeManager::summary_json();
            if let Some(obj) = summary.as_object_mut() {
                obj.insert(
                    "external_provider_policies".into(),
                    json!(crate::execution_backends::list_external_provider_env_policies(store)),
                );
                obj.insert("ok".into(), json!(true));
            }
            Ok(summary)
        },
        "runtime_environment_policy_set" => {
            let provider_id = args.req_str_non_empty(&["provider_id", "backend_id", "id"], "invalid_params", "missing provider_id")?;
            let raw_policy = args.req_str_non_empty(&["policy", "environment_policy"], "invalid_params", "missing policy")?;
            let policy = nola_tools::ExecutionEnvironmentPolicy::parse_strict(raw_policy)
                .map_err(|e| ("invalid_params", e))?;
            let plugin_id = args.str_non_empty(&["plugin_id"]).map(ToString::to_string);
            let binding = crate::execution_backends::set_external_provider_env_policy(store, provider_id, policy, plugin_id)
                .map_err(|e| ("invalid_params", e))?;
            Ok(json!({
                "ok": true,
                "provider_id": provider_id.trim().to_ascii_lowercase(),
                "binding": binding,
                "external_provider_policies": crate::execution_backends::list_external_provider_env_policies(store),
            }))
        },
        "execution_backend_profile_get" => {
            let backend_id = args.req_str_non_empty(&["backend_id", "provider_id", "id"], "invalid_params", "missing backend_id")?;
            let profile = crate::execution_backends::get_external_agent_profile_json(store, backend_id)
                .map_err(|e| ("invalid_params", e))?;
            Ok(json!({ "ok": true, "profile": profile }))
        },
        "execution_backend_profile_set" => {
            let backend_id = args.req_str_non_empty(&["backend_id", "provider_id", "id"], "invalid_params", "missing backend_id")?;
            let profile = crate::execution_backends::set_external_agent_profile(store, backend_id, args)
                .map_err(|e| ("invalid_params", e))?;
            Ok(json!({ "ok": true, "profile": profile }))
        },
        "model_provider_presets" => {
            Ok(json!({ "ok": true, "presets": crate::web_api::canonical_model_provider_presets() }))
        },
        "model_endpoints_discover" => {
            let base_url = args.req_str_non_empty(&["base_url", "baseURL", "endpoint"], "invalid_params", "missing base_url")?;
            let wire_protocol = args.str_non_empty(&["wire_protocol", "wireProtocol", "protocol"]).unwrap_or("chat_completions");
            let mut api_key = args.str_non_empty(&["api_key", "apiKey"]).unwrap_or("").to_string();
            let mut headers = std::collections::BTreeMap::new();
            if let Some(ep_id) = args.str_non_empty(&["endpoint_id", "endpointId", "connection_id"]) {
                let cfg = crate::config::load_active_config(store);
                if let Some(conn) = cfg.llm.connections.iter().find(|c| c.id == ep_id) {
                    if api_key.is_empty()
                        && url::Url::parse(&conn.endpoint).ok().map(|u| u.origin())
                            == url::Url::parse(base_url).ok().map(|u| u.origin())
                    {
                        api_key = crate::config::resolve_connection_api_key(conn).unwrap_or_default();
                    }
                    headers = conn.headers.clone();
                }
            }
            if let Some(hobj) = args.get("headers").and_then(Value::as_object) {
                for (k, v) in hobj {
                    if let Some(s) = v.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                        let key = k.trim();
                        if !key.is_empty() { headers.insert(key.to_string(), s.to_string()); }
                    }
                }
            }
            let rows = crate::model_catalog::discover_provider_models_catalog_with_headers(base_url, wire_protocol, &api_key, &headers)
                .map_err(|e| ("model_discovery_failed", e))?;
            Ok(json!({
                "ok": true,
                "models": rows.iter().map(|r| &r["model_id"]).collect::<Vec<_>>(),
                "catalog": rows,
            }))
        },
        "runtime_plugin_env_ensure" => {
            let plugin_id = args.req_str_non_empty(&["plugin_id", "id"], "invalid_params", "missing plugin_id")?;
            let prepared = nola_tools::RuntimeManager::ensure_plugin_environment(plugin_id, None)
                .map_err(|e| ("invalid_params", e))?;
            Ok(json!({ "ok": true, "environment": prepared }))
        },
        "runtime_plugin_env_remove" => {
            let plugin_id = args.req_str_non_empty(&["plugin_id", "id"], "invalid_params", "missing plugin_id")?;
            let removed = nola_tools::RuntimeManager::remove_plugin_environment(plugin_id)
                .map_err(|e| ("invalid_params", e))?;
            Ok(json!({ "ok": true, "plugin_id": plugin_id, "removed": removed }))
        },
        "plugin_skills_list" => {
            let skills = nola_modules::skills::discover_skills_detailed(store, &suite.workspace_root, suite.user_home.as_deref());
            Ok(json!({"skills": skills.into_iter().filter(|s| s["plugin_id"].is_string()).map(|s| json!({
                "id":s["id"], "plugin_id":s["plugin_id"], "name":s["name"], "description":s["description"],
                "enabled":s["enabled"], "path":s["path"]
            })).collect::<Vec<_>>() }))
        },
        "plugin_configuration_get" | "plugin_configuration_save" => {
            use nola_modules::local_models_plugins::bundle::Bundle;
            let id = args.req_str_non_empty(&["plugin_id"], "invalid_params", "missing plugin_id")?;
            let invalid = |e| ("invalid_params", e);
            let mut bundle = match Bundle::load(store, id) {
                Ok(existing) => existing,
                Err(_) if cmd_type == "plugin_configuration_get" => {
                    // Allow inspecting any installed/discovered plugin even if it
                    // declares no settings/providers/sources bundle record.
                    let catalog = nola_modules::list_harness_plugins(Some(store), &suite.workspace_root);
                    let exists = catalog["plugins"].as_array().is_some_and(|arr| arr.iter().any(|p| p["id"] == id));
                    if !exists {
                        return Err(("invalid_params", "plugin_not_registered".into()));
                    }
                    Bundle::default()
                }
                Err(e) => return Err(invalid(e)),
            };
            if cmd_type == "plugin_configuration_save" {
                let previous = bundle.clone();
                bundle.apply(args).map_err(invalid)?;
                let vault = crate::config::open_vault_for_store(store).map_err(invalid)?;
                if !bundle.refs.is_empty() && store.get_kv(crate::config::KV_VAULT_PATH).storage_err()?.is_none() {
                    crate::config::bind_store_vault_path(store, &crate::config::resolve_vault_path_for_store(store)).map_err(invalid)?;
                }
                let mut cfg = crate::config::AppliedConfig::default();
                let mut models = vec![];
                for spec in &bundle.providers {
                    let conn = plugin_connection(spec, None);
                    let extra = cfg.connection_extras.entry(conn.id.clone()).or_default();
                    extra.name = Some(spec.name.clone());
                    extra.credential_ref = bundle.bindings.get(&spec.id).and_then(|key| bundle.refs.get(key)).cloned();
                    let extra = json!(extra);
                    cfg.llm.connections.push(conn.clone());
                    let record = crate::model_control::connections::config_connection_to_canonical_record(store, &cfg, &conn);
                    models.push((json!(conn), extra, record));
                }
                if !models.is_empty() { crate::config::validate_config(&cfg).map_err(invalid)?; }
                // Preserve file-backed connections when the first plugin materializes the applied config.
                let initial = if !models.is_empty() && store.get_kv(crate::config::KV_APPLIED_CONFIG).storage_err()?.is_none() {
                    let current = crate::config::load_active_config(store);
                    Some(crate::config::prepare_config_with_vault(&vault, &current).map_err(invalid)?)
                } else { None };
                bundle.commit(store, id, &previous, &models, initial, &vault, args).map_err(invalid)?;
            }
            let mut view = bundle.view(store, id);
            if let Some(obj) = view.as_object_mut() {
                let catalog = nola_modules::list_harness_plugins(Some(store), &suite.workspace_root);
                let (hooks_enabled, plugin_hooks_enabled) =
                    nola_modules::local_models_plugins::read_hooks_settings(store);
                if let Some(meta) = catalog["plugins"].as_array().and_then(|arr| arr.iter().find(|p| p["id"] == id)) {
                    obj.insert("plugin".into(), json!({
                        "id": meta["id"],
                        "name": meta["name"],
                        "version": meta["version"],
                        "runtime": meta["runtime"],
                        "enabled": meta["enabled"],
                    }));
                    obj.insert("needs_configuration".into(), meta["needs_configuration"].clone());
                    obj.insert("mcp_paused_for_config".into(), meta["mcp_paused_for_config"].clone());
                    obj.insert("hooks_count".into(), meta["hooks_count"].clone());
                    obj.insert("hooks_active".into(), meta["hooks_active"].clone());
                }
                obj.insert("hooks_enabled".into(), json!(hooks_enabled));
                obj.insert("plugin_hooks_enabled".into(), json!(plugin_hooks_enabled));
                let pages: Vec<Value> = nola_modules::list_plugin_pages(store, &suite.workspace_root)
                    .into_iter()
                    .filter(|p| p["plugin_id"] == id)
                    .map(|p| json!({"id": p["id"], "title": p["title"], "render_mode": p["render_mode"]}))
                    .collect();
                let skills: Vec<Value> = nola_modules::skills::discover_skills_detailed(store, &suite.workspace_root, suite.user_home.as_deref())
                    .into_iter()
                    .filter(|s| s["plugin_id"] == id)
                    .map(|s| json!({"id": s["id"], "name": s["name"], "description": s["description"]}))
                    .collect();
                obj.insert("pages".into(), json!(pages));
                obj.insert("skills".into(), json!(skills));
            }
            Ok(view)
        },
        "plugin_model_provider_activate" => {
            let provider_id = args.req_str_non_empty(&["provider_id", "id"], "invalid_params", "missing provider_id")?;
            let plugin_filter = args.str_non_empty(&["plugin_id"]);
            let providers = nola_modules::list_plugin_model_providers(store, &suite.workspace_root);
            let Some(spec) = providers.into_iter().find(|p| {
                p.id == provider_id && plugin_filter.is_none_or(|pf| p.plugin_id == pf)
            }) else { return Err(("not_found", format!("plugin model provider '{provider_id}' not found"))); };
            if nola_modules::local_models_plugins::bundle::Bundle::load(store, &spec.plugin_id)
                .is_ok_and(|b| b.bindings.contains_key(&spec.id)) {
                return Err(("invalid_params", "plugin_configuration_required".into()));
            }
            let explicit_key = args.str_non_empty(&["api_key", "apiKey"]).map(ToString::to_string);
            let changes_key = explicit_key.is_some();
            let conn = plugin_connection(&spec, explicit_key);
            let conn_id = conn.id.clone();
            let mut edit = crate::model_control::edit::ModelConfigEdit::load(store, &conn_id)?;
            let cfg = &mut edit.cfg;
            if let Some(existing) = cfg.llm.connections.iter_mut().find(|c| c.id == conn_id) {
                *existing = conn.clone();
            } else { cfg.llm.connections.push(conn.clone()); }
            edit.commit(store, changes_key, Some("plugin"))?;
            Ok(json!({
                "ok": true,
                "connection_id": conn_id,
                "provider": spec
            }))
        },
        "plugin_page_read" => {
            let page_id = args.req_str_non_empty(&["id", "full_page_id", "page_id"], "invalid_params", "missing page id")?;
            nola_modules::read_plugin_page_document(store, &suite.workspace_root, page_id)
                .map_err(|e| if e.starts_with("plugin_page_not_found") { ("not_found", e) } else { ("invalid_params", e) })
        },
        "plugin_page_sidebar_patch" => {
            let page_id = args.req_str_non_empty(&["id", "full_page_id", "page_id"], "invalid_params", "missing page id")?;
            nola_modules::patch_plugin_page_sidebar(store, page_id, args.get("pinned").and_then(Value::as_bool), args.get("order").and_then(Value::as_i64))
                .map_err(|e| ("invalid_params", e))
        },
        "plugin_test" => {
            let plugin_id = args.req_str_non_empty(&["id", "plugin_id"], "invalid_params", "missing plugin id")?;
            Ok(nola_modules::test_plugin(store, &suite.workspace_root, plugin_id))
        },
        "plugin_storage_get" | "plugin_storage_set" | "plugin_storage_delete" => {
            let plugin_id = args.req_str_non_empty(&["plugin_id", "id"], "invalid_params", "missing plugin_id")?;
            let key = args.req_str_non_empty(&["key"], "invalid_params", "missing key")?;
            let mut out = json!({"ok": true, "plugin_id": plugin_id, "key": key});
            match cmd_type {
                "plugin_storage_get" => { out["value"] = json!(nola_modules::plugin_storage_get(store, plugin_id, key).map_err(|e| ("invalid_params", e))?); }
                "plugin_storage_set" => { out["value"] = nola_modules::plugin_storage_set(store, plugin_id, key, args.get("value").cloned().unwrap_or(Value::Null)).map_err(|e| ("invalid_params", e))?; }
                _ => { out["deleted"] = json!(nola_modules::plugin_storage_delete(store, plugin_id, key).map_err(|e| ("invalid_params", e))?); }
            }
            Ok(out)
        },
        "custom_tool_create" | "custom_tool_update" => {
            let payload = args.get("tool").unwrap_or(args);
            let secret_keys = &["secret", "api_key", "token"];
            let secret = args.str_any(secret_keys).or_else(|| payload.str_any(secret_keys));
            let existing = if cmd_type == "custom_tool_update" {
                let id = args.req_str_non_empty(&["id", "tool_id"], "invalid_params", "missing id")?;
                Some(nola_modules::custom_tools::get_custom_tool(store, id).storage_err()?
                    .ok_or(("not_found", format!("custom tool not found: {id}")))?)
            } else { None };
            let saved = nola_modules::custom_tools::upsert_custom_tool(store, tool_definition(payload, existing, "custom tool")?, secret)
                .map_err(|e| ("invalid_params", e))?;
            Ok(json!({"ok": true, "tool": saved}))
        },
        "custom_tool_delete" => {
            let id = args.req_str_non_empty(&["id", "tool_id"], "invalid_params", "missing id")?;
            Ok(json!({"ok": true, "deleted": nola_modules::custom_tools::delete_custom_tool(store, id).storage_err()?, "id": id}))
        },
        "custom_tool_test" => {
            let id = args.req_str_non_empty(&["id", "tool_id"], "invalid_params", "missing id")?;
            let def = nola_modules::custom_tools::get_custom_tool(store, id).storage_err()?
                .ok_or(("not_found", format!("custom tool not found: {id}")))?;
            let test_args = args.get("arguments").or_else(|| args.get("args")).cloned().unwrap_or_else(|| json!({}));
            let ws_root = args.str_any(&["workspace_root"]).map(PathBuf::from).unwrap_or_else(|| suite.workspace_root.clone());
            let mut ctx = nola_tools::ToolContext::new(&ws_root);
            ctx.session_id = format!("custom_tool_test:{id}");
            let res = nola_modules::custom_tools::execute_custom_tool(store, &def, &ctx, test_args);
            Ok(json!({"ok": !res.is_error, "isError": res.is_error, "display": res.payload.ui_summary(), "output": res.payload.to_model_value()}))
        },
        "toolsets_list" => nola_modules::custom_tools::toolset_directory(suite).storage_err(),
        "toolset_create" | "toolset_update" => {
            let payload = args.get("toolset").unwrap_or(args);
            let existing = if cmd_type == "toolset_update" {
                let id = args.req_str_non_empty(&["id", "toolset_id"], "invalid_params", "missing id")?;
                Some(nola_modules::custom_tools::list_toolsets(store).storage_err()?.into_iter().find(|item| item.id == id)
                    .ok_or(("not_found", format!("toolset not found: {id}")))?)
            } else { None };
            let saved = nola_modules::custom_tools::upsert_toolset(store, tool_definition(payload, existing, "toolset")?)
                .map_err(|e| ("invalid_params", e))?;
            Ok(json!({"ok": true, "toolset": saved}))
        },
        "toolset_delete" => {
            let id = args.req_str_non_empty(&["id", "toolset_id"], "invalid_params", "missing id")?;
            Ok(json!({"ok": true, "deleted": nola_modules::custom_tools::delete_toolset(store, id).map_err(|e| ("invalid_params", e.to_string()))?, "id": id}))
        },
        "toolset_export" => {
            let id = args.req_str_non_empty(&["id", "toolset_id"], "invalid_params", "missing id")?;
            Ok(json!({"ok": true, "bundle": nola_modules::custom_tools::export_toolset_bundle(store, id).map_err(|e| ("not_found", e.to_string()))?}))
        },
        "toolset_import" => {
            let bundle: nola_modules::custom_tools::ToolsetExportBundle = serde_json::from_value(args.get("bundle").unwrap_or(args).clone())
                .map_err(|e| ("invalid_params", format!("invalid toolset bundle: {e}")))?;
            let (ts, tools) = nola_modules::custom_tools::import_toolset_bundle(store, bundle).map_err(|e| ("invalid_params", e.to_string()))?;
            Ok(json!({"ok": true, "toolset": ts, "customTools": tools}))
        },
        "sessions_list" | "list_conversations" | "list_root_conversations" => {
            let roots = cmd_type == "list_root_conversations";
            let query = args.get("query").unwrap_or(args);
            if roots && query["handoff_only"] == true {
                return crate::continuity::handoff_directory(store, query);
            }
            let include_automation = query.bool_any(&["include_automation"]) == Some(true);
            let limit = query.u64_any(&["limit"]).unwrap_or(200).clamp(1, 1024) as usize;
            let offset = query.u64_any(&["offset"]).unwrap_or(0).min(i64::MAX as u64) as usize;
            let (sessions, conversations) = if query.bool_any(&["directory_only"]) == Some(true) {
                let directory = store.conversation_directory_page(limit, offset, roots, include_automation).storage_err()?;
                let mut bots = crate::bot_conversation::DirectoryBots::default();
                let mut models = crate::conversation_model::Selections::default();
                let mut sessions = Vec::with_capacity(directory.len());
                let mut conversations = Vec::with_capacity(directory.len());
                for row in directory {
                    let settings_json = bots.settings(store, &row.meta, row.settings.and_then(context::settings_json_string));
                    let settings_json = models.project(store, &row.session, &row.meta, settings_json)
                        .unwrap_or_else(|| "{}".to_owned());
                    let mut session = row.session;
                    let shelf = ConversationShelf::read(&row.meta, row.last_user_message_at_ms, session.created_at_ms);
                    let is_manual_title = matches!(row.meta.str_any(&["titleSource"]), Some("user" | "manual"));
                    if !is_manual_title
                        && row.last_user_message_at_ms.is_some()
                        && row.meta.str_non_empty(&["botId", "bot_id"]).is_some()
                        && row.meta.str_non_empty(&["botName", "bot_name"]).is_some_and(|bn| {
                            let t = session.title.trim();
                            let b = bn.trim();
                            !b.is_empty() && (t.eq_ignore_ascii_case(b) || t == b)
                        })
                    {
                        if let Some(topic) = store
                            .first_user_value(&session.id, |_, p| {
                                Some(nola_engine::conversation_title::message_title(p))
                            })
                            .ok()
                            .flatten()
                            .flatten()
                            .filter(|t| !t.trim().is_empty())
                        {
                            session.title = topic;
                        }
                    }
                    conversations.push(json!({
                        "id": session.id, "title": session.title, "workspace_root": session.workspace_root,
                        "last_user_message_at_ms": row.last_user_message_at_ms,
                        "created_at_ms": session.created_at_ms, "updated_at_ms": session.updated_at_ms,
                        "isPinned": shelf.pinned, "isArchived": shelf.archived, "idleSinceMs": shelf.idle_since_ms,
                        "revision": crate::web_api::session_revision(&row.meta),
                        "configurationRevision": row.meta.i64_any(&["configurationRevision"]).unwrap_or(1).max(1),
                        "settings_json": settings_json
                    }));
                    sessions.push(session);
                }
                (sessions, conversations)
            } else {
                let sessions = store.conversation_page(limit, offset, roots, include_automation).storage_err()?;
                let conversations = crate::web_api::sessions_to_conversation_json(store, &sessions);
                (sessions, conversations)
            };
            if roots { return Ok(json!({"conversations": conversations, "sessions": sessions})); }
            let goals: Vec<Value> = suite.list_records("goal").unwrap_or_default();
            let rooms: Vec<Value> = suite.list_records("agent_room").unwrap_or_default();
            Ok(json!({"sessions": sessions, "conversations": conversations, "goals": goals, "rooms": rooms}))
        },
        "load_conversation" | "load_conversation_projection_v1" | "load_conversation_projection_window_v1" => {
            let projected = cmd_type != "load_conversation";
            let id = args.req_str(&["conversation_id", "id"], "invalid_argument", "missing conversation_id")?;
            let Some(sess) = get_session_case_insensitive(store, id).storage_err()? else { return Ok(Value::Null); };
            // Settings reads must not replay the transcript, resolve model
            // context or serialize potentially large attachment events.
            if !projected && args.bool_any(&["header_only"]) == Some(true) {
                let meta = store.get_kv(&crate::web_api::session_meta_key(&sess.id)).storage_err()?.unwrap_or(Value::Null);
                let include_sources = args.bool_any(&["include_source_overrides"]) == Some(true);
                let mut overrides = serde_json::Map::new();
                if include_sources {
                    for source in suite.list_records::<Value>("data_source").storage_err()? {
                        if !source["deleted_at_ms"].is_null() { continue; }
                        let Some(key) = source["id"].as_str() else { continue };
                        let value = store.get_kv(&format!("ds_override:{}:{key}", sess.id)).storage_err()?.unwrap_or_else(|| json!("inherit"));
                        overrides.insert(key.to_owned(), json!(nola_modules::source_access::canonical_override(&value).unwrap_or("disabled")));
                    }
                }
                let header_settings = context::settings_with_meta(store, &sess.id, &meta);
                let last_user = store.last_user_message_at_ms(&sess.id).storage_err()?;
                let shelf = ConversationShelf::read(&meta, last_user, sess.created_at_ms);
                return Ok(json!({
                    "id": sess.id, "title": sess.title, "created_at_ms": sess.created_at_ms, "updated_at_ms": sess.updated_at_ms,
                    "revision": crate::web_api::session_revision(&meta),
                    "configuration_revision": meta.i64_any(&["configurationRevision"]).unwrap_or(1).max(1),
                    "settings_json": header_settings,
                    "isPinned": shelf.pinned, "isArchived": shelf.archived, "idleSinceMs": shelf.idle_since_ms,
                    "last_user_message_at_ms": last_user,
                    "source_overrides": include_sources.then_some(overrides),
                    "messages": []
                }));
            }
            let before_ordinal = args.i64_any(&["before_ordinal"]);
            let limit = args.u64_any(&["limit"]).map(|n| n.clamp(1, 500) as usize);
            let window = args.bool_any(&["window_only"]) == Some(true);
            let effective_before = before_ordinal.or_else(|| limit.filter(|_| projected || window).map(|_| i64::MAX));
            if window { return Ok(context::conversation_window_response(store, &sess, limit, effective_before, projected)); }
            Ok(build_conversation_projection_response(store, &sess, 0, limit, effective_before, projected))
        },
        "load_conversation_projection_page_v1" => {
            let Some(sess) = get_session_case_insensitive(store, req_conv(args)?).storage_err()? else { return Ok(Value::Null); };
            let offset = args.u64_any(&["offset"]).unwrap_or(0) as usize;
            let limit = args.u64_any(&["limit"]).map(|n| n.clamp(1, 500) as usize);
            Ok(build_conversation_projection_response(store, &sess, offset, limit, None, true))
        },
        "load_conversation_projection_window_update_v1" => {
            let Some(sess) = get_session_case_insensitive(store, req_conv(args)?).storage_err()? else { return Ok(Value::Null); };
            let after_seq = args.i64_any(&["after_sequence"]).unwrap_or(0);
            let limit = args.u64_any(&["limit"]).map(|n| n.clamp(1, 500) as usize);
            let effective_before = args.i64_any(&["before_ordinal"]).or_else(|| limit.map(|_| i64::MAX));
            let resp = build_conversation_projection_response(store, &sess, 0, limit, effective_before, true);
            let event_seq = resp.i64_any(&["event_sequence"]).unwrap_or(0);
            Ok(if event_seq <= after_seq { Value::Null } else { resp })
        },
        "load_conversation_settings" => {
            let id = req_conv(args)?;
            let eff_id = resolve_canonical_session_id(store, id);
            Ok(load_conversation_settings_str(store, &eff_id).map(Value::String).unwrap_or(Value::Null))
        },
        "load_session_projection" => {
            let raw_id = args.req_str(&["conversation_id", "session_id", "id"], "invalid_argument", "missing conversation_id")?;
            if args["view"] == "progress" {
                return crate::runtime_state::inspector_projection(store, raw_id, true, reader_locale(args)).storage_err();
            }
            let (id_owned, durable_proj, goals, source, saved) = store.with_read_snapshot(|view| {
                let session = crate::runtime_state::session_in_snapshot(view, raw_id)?;
                let id = session.as_ref().map_or(raw_id, |s| s.id.as_str());
                let saved = view.get_kv(&format!("session_projection:{id}"))?;
                Ok((id.to_owned(),
                    crate::runtime_state::project_tasks(view, raw_id, id, saved.as_ref())?,
                    crate::conversation_goals::snapshot(view, id)?,
                    serde_json::to_value(view.conversation_source_owner(id)?)?, saved))
            }).storage_err()?;
            let id = id_owned.as_str();
            let has_durable_tasks = durable_proj.arr_any(&["order"]).is_some_and(|a| !a.is_empty());
            if let Some(mut stored) = saved.filter(Value::is_object) {
                stored["conversation_id"] = json!(raw_id);
                stored["source"] = source["kind"].clone();
                stored["source_host_id"] = source["source_host_id"].clone();
                stored["goal_projection"] = goals.projection;
                stored["task_projection"] = durable_proj;
                return Ok(stored);
            }
            if !has_durable_tasks && goals.current.is_null() { return Ok(Value::Null); }
            let rev = store.kv_opt(&crate::web_api::session_meta_key(id)).and_then(|v| v.i64_any(&["revision"])).unwrap_or(1).max(1);
            let event_cursor = latest_projection_sequence(store, id);
            let now_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
            Ok(json!({
                "conversation_id": raw_id,
                "source": source["kind"],
                "source_host_id": source["source_host_id"],
                "store_revision": rev,
                "core_revision": rev as u64,
                "event_cursor": event_cursor,
                "capability_catalog_revision": 0u64,
                "checkpoint_created_at_ms": now_ms,
                "conversation_projection": {},
                "task_projection": durable_proj,
                "goal_projection": goals.projection,
                "memory_projection": {},
                "memory_runtime_projection": {},
                "skill_runtime_projection": {},
                "permission_projection": {},
                "permission_rule_set": {},
                "context_usage": build_context_usage_json(store, id, rev),
            }))
        },
        "load_conversation_context_usage_v1" => {
            let raw_id = args.req_str(&["conversation_id", "session_id", "id"], "invalid_argument", "missing conversation_id")?;
            // The header and the usage receipt must read the same stored scope.
            // Apple UUIDs often arrive in uppercase even for lowercase IDs.
            let id = resolve_canonical_session_id(store, raw_id);
            let rev = store.kv_opt(&crate::web_api::session_meta_key(&id)).and_then(|v| v.i64_any(&["revision"])).unwrap_or(1).max(1);
            Ok(build_context_usage_json(store, &id, rev))
        },
        "read_permission_configuration" => {
            let id = args.str_any(&["conversation_id", "id"]);
            let (profile, rev) = read_permission_state(store, id);
            let grants = load_durable_permission_grants(store, id);
            let pending = load_pending_permission_requests(store, id);
            let active_run = id.and_then(|cid| lookup_active_run(store, cid));
            let active_run_id = active_run.as_ref().and_then(|r| r.str_non_empty(&["run_id"]));
            let (owner, state) = if let Some(run_id) = active_run_id {
                let assistant_id = active_run.as_ref().and_then(|r| r.str_non_empty(&["assistant_message_id"])).map(str::to_owned)
                    .unwrap_or_else(|| format!("{run_id}:assistant"));
                (json!({"kind": "local", "run_id": run_id, "assistant_message_id": assistant_id}), "active")
            } else { (json!({"kind": "inactive"}), "inactive") };
            Ok(json!({
                "conversation_id": id, "permission_profile": profile, "permission_mode": profile,
                "revision": rev, "configuration_revision": rev, "owner": owner,
                "state": state, "grants": grants, "pending_requests": pending
            }))
        },
        "load_conversation_permission_projection_v1" => {
            let id = args.req_str(&["conversation_id", "id"], "invalid_argument", "missing conversation_id")?;
            let grants = load_durable_permission_grants(store, Some(id));
            if let Some(rid) = args.str_any(&["run_id"]) {
                let run = store.kv_opt(&format!("committed_run:{rid}"));
                let is_terminal = run.as_ref().is_some_and(|r| {
                    matches!(r.str_any(&["status"]), Some("completed" | "finished" | "failed" | "cancelled"))
                });
                let perm_rev = run.as_ref().and_then(|r| r.u64_any(&["permission_projection_revision"])).unwrap_or(1);
                return Ok(json!({
                    "conversation_id": id,
                    "run_id": rid,
                    "session_id": run.as_ref().and_then(|r| r.str_any(&["session_id"])).unwrap_or(id),
                    "active_turn_id": if is_terminal { Value::Null } else { run.as_ref().and_then(|r| r.get("turn_id")).cloned().unwrap_or(Value::Null) },
                    "permission_projection_revision": perm_rev,
                    "event_cursor": run.as_ref().and_then(|r| r.u64_any(&["sequence"])).unwrap_or(1),
                    "permissions": {
                        "revision": perm_rev,
                        "pending": run.as_ref().and_then(|r| r.arr_any(&["pending_permissions"])).cloned().unwrap_or_default()
                    },
                    "grants": grants
                }));
            }
            let (profile, rev) = read_permission_state(store, Some(id));
            let pending = load_pending_permission_requests(store, Some(id));
            Ok(json!({
                "conversation_id": id, "permission_profile": profile, "revision": rev,
                "pending_requests": pending, "pending": pending, "grants": grants
            }))
        },
        "active_run" => {
            if let Some(cid) = args.str_non_empty(&["conversation_id", "id"]) {
                let Some(found) = foreground_run(store, cid)? else { return Ok(Value::Null); };
                Ok(json!({
                    "active": true, "run": found, "run_id": found["run_id"],
                    "kind": found.get("kind").cloned().unwrap_or_else(|| json!("conversation")),
                    "assistant_message_id": found["assistant_message_id"],
                    "next_event_sequence": found.i64_any(&["next_event_sequence"]).unwrap_or(1),
                    "invocation_config_digest": found["invocation_config_digest"], "conversation_id": cid
                }))
            } else {
                let runs: Vec<Value> = store.list_kv_prefix("current_run:").storage_err()?
                    .into_iter().map(|(_, run)| run).filter(Value::is_object).collect();
                Ok(json!({"active": !runs.is_empty(), "run": runs.first().cloned().unwrap_or(Value::Null), "runs": runs, "conversation_id": Value::Null}))
            }
        },
        "load_conversation_export_page" => {
            let id = args.req_str(&["conversation_id", "id"], "invalid_argument", "missing conversation_id")?;
            let sess = get_session_case_insensitive(store, id).storage_err()?.ok_or(("not_found", format!("conversation '{id}' not found")))?;
            let eff_id = sess.id.as_str();
            let rev = check_conversation_revision(store, eff_id, args.i64_any(&["expected_revision"]))?;
            let after_ordinal = args.i64_any(&["after_ordinal"]).unwrap_or(0);
            let limit = args.u64_any(&["limit", "page_size"]).unwrap_or(100).clamp(1, 500) as usize;
            let (raw_messages, _) = crate::web_api::reconstruct_v2_messages(store, eff_id);
            let all_pages: Vec<Value> = raw_messages.iter().enumerate().filter(|(idx, _)| (*idx as i64 + 1) > after_ordinal).map(|(idx, m)| {
                    let msg_id = m.str_or(&["id"], "msg");
                    let parts: Vec<Value> = if let Some(ps) = m.arr_any(&["parts"]) {
                        ps.iter().enumerate().map(|(pi, p)| {
                                let pid = p.str_any(&["id", "part_id"]).map(str::to_owned).unwrap_or_else(|| format!("{msg_id}:part-{pi}"));
                                let json_bytes = p.val_any(&["content_json", "contentJson"])
                                    .map(|v| v.as_str().map_or_else(|| v.to_string().len(), str::len)).unwrap_or(0);
                                json!({
                                    "id": pid, "kind": p.str_or(&["kind"], "text"),
                                    "content_text_utf8_bytes": p.str_any(&["content_text", "contentText", "text"]).map_or(0, str::len),
                                    "content_json_utf8_bytes": json_bytes
                                })
                            }).collect()
                    } else {
                        vec![json!({
                            "id": format!("{msg_id}:text"), "kind": "text", "content_text_utf8_bytes": m.str_or(&["content"], "").len(),
                            "content_json_utf8_bytes": 0
                        })]
                    };
                    json!({"id": msg_id, "role": m.str_or(&["role"], "user"), "ordinal": (idx + 1) as i64, "parts": parts})
                }).collect();
            let has_more = all_pages.len() > limit;
            let page_msgs: Vec<Value> = all_pages.into_iter().take(limit).collect();
            let next_ordinal = has_more.then(|| page_msgs.last().and_then(|m| m.get("ordinal")).cloned()).flatten();
            Ok(json!({
                "conversation": { "id": sess.id, "title": sess.title, "revision": rev,
                "created_at_ms": sess.created_at_ms, "updated_at_ms": sess.updated_at_ms }, "conversation_id": sess.id,
                "messages": page_msgs, "has_more": has_more, "next_ordinal": next_ordinal
            }))
        },
        "read_conversation_export_range" => {
            let id = args.req_str(&["conversation_id", "id"], "invalid_argument", "missing conversation_id")?;
            let msg_id = args.req_str(&["message_id"], "invalid_argument", "missing message_id")?;
            let part_id = args.req_str(&["part_id"], "invalid_argument", "missing part_id")?;
            let field = args.str_or(&["field"], "content_text");
            let rev = check_conversation_revision(store, id, args.i64_any(&["expected_revision"]))?;
            let (raw_messages, _) = crate::web_api::reconstruct_v2_messages(store, id);
            let target_msg = raw_messages.iter().find(|m| m.str_any(&["id"]) == Some(msg_id))
                .ok_or(("not_found", format!("message '{msg_id}' not found")))?;
            let full_text: String = if let Some(ps) = target_msg.arr_any(&["parts"]) {
                let p = ps.iter().enumerate().find(|(pi, p)| {
                        p.str_any(&["id", "part_id"]).map(str::to_owned).unwrap_or_else(|| format!("{msg_id}:part-{pi}"))
                            == part_id
                    }).map(|(_, p)| p).ok_or(("not_found", format!("part '{part_id}' not found")))?;
                if field == "content_json" {
                    p.val_any(&["content_json", "contentJson"]).map(|v| v.as_str().map(str::to_owned).unwrap_or_else(|| v.to_string()))
                        .unwrap_or_default()
                } else { p.str_or(&["content_text", "contentText", "text"], "").to_string() }
            } else if field == "content_json" {
                String::new()
            } else { target_msg.str_or(&["content"], "").to_string() };
            let total_bytes = full_text.len();
            let offset = args.u64_any(&["offset_bytes"]).unwrap_or(0) as usize;
            let limit = args.u64_any(&["limit_bytes"]).unwrap_or(32_768).max(1) as usize;
            let (start, end, slice) = slice_utf8_byte_range(&full_text, offset, limit, false, true);
            Ok(json!({
                "revision": rev, "conversation_id": id, "message_id": msg_id, "part_id": part_id,
                "field": field, "total_utf8_bytes": total_bytes, "offset_bytes": start,
                "next_offset_bytes": end, "end_of_content": end >= total_bytes, "text": slice
            }))
        },
        "list_activity" => activity::list(store, suite, args),
        "load_activity_detail" => activity::detail(store, suite, args),
        "load_today_facts" => {
            let today = Utc::now().date_naive();
            let start_of_day_ms = today.and_hms_opt(0, 0, 0).map(|dt| dt.and_utc().timestamp_millis()).unwrap_or(0);
            let sessions = store.list_root_sessions(200).storage_err()?;
            // The directory needs only the metadata revision, never a history/token projection.
            let keys: Vec<_> = sessions.iter().flat_map(|s| [
                crate::web_api::session_meta_key(&s.id),
                format!("open_waits:{}", s.id),
                format!("owned_task_waits:{}", s.id),
                format!("owned_task_permissions:{}", s.id),
                format!("permission_projection:{}", s.id),
                format!("active_run_owner:{}", s.id),
            ]).collect();
            let mut records = store.get_kv_batch(&keys).storage_err()?;
            let waiting = crate::shared_conversation_runtime().interactions().waiting_conversation_ids();
            let mut conversations: Vec<Value> = Vec::with_capacity(sessions.len());
            let mut attention_list: Vec<Value> = Vec::new();
            for s in &sessions {
                let revision = records.get(&crate::web_api::session_meta_key(&s.id)).map(crate::web_api::session_revision).unwrap_or(1);
                let mut take_list = |prefix: &str| match records.remove(&format!("{prefix}:{}", s.id)) {
                    Some(Value::Array(items)) => items,
                    _ => Vec::new(),
                };
                let open_waits = take_list("open_waits");
                let owned_task_waits = take_list("owned_task_waits");
                let owned_task_permissions = take_list("owned_task_permissions");
                let permission_projection = records.remove(&format!("permission_projection:{}", s.id));
                let active_run = records.remove(&format!("active_run_owner:{}", s.id)).filter(|v| {
                        v.str_any(&["run_id"]).is_some() && v.str_any(&["assistant_message_id"]).is_some()
                    });
                let needs_response = waiting.contains(&s.id) || !open_waits.is_empty() || !owned_task_waits.is_empty()
                    || !owned_task_permissions.is_empty();
                if needs_response {
                    attention_list.push(json!({"conversation_id": s.id, "title": s.title, "reason": "waiting_for_user_input"}));
                }
                conversations.push(json!({
                    "conversation_id": s.id, "title": s.title, "revision": revision, "updated_at_ms": s.updated_at_ms,
                    "needs_response": needs_response, "active_run": active_run.unwrap_or(Value::Null),
                    "permission_projection": permission_projection.unwrap_or(Value::Null), "open_waits": open_waits,
                    "owned_task_waits": owned_task_waits, "owned_task_permissions": owned_task_permissions, "expert_contexts": []
                }));
            }
            let sessions_today: Vec<Value> = sessions.iter().filter(|s| s.updated_at_ms >= start_of_day_ms).map(|s| {
                    json!({"id": s.id, "title": s.title, "updated_at": crate::web_api::ms_to_rfc3339(s.updated_at_ms)})
                }).collect();
            let goals: Vec<GoalRecord> = suite.list_records("goal").unwrap_or_default();
            let active_goals: Vec<Value> = goals.iter().filter(|g| matches!(g.status, GoalStatus::Pending | GoalStatus::Running))
                .map(|g| json!({"id": g.id, "title": g.title, "status": g.status})).collect();
            let completed_today: Vec<Value> = goals.iter().filter(|g| g.status == GoalStatus::Completed && g.updated_at_ms >= start_of_day_ms)
                .map(|g| json!({"id": g.id, "title": g.title, "status": g.status})).collect();
            for g in &goals {
                if g.status == GoalStatus::Failed { attention_list.push(json!({"goal_id": g.id, "title": g.title, "reason": "goal_failed"})); }
            }
            let facts = vec![
                format!("{} conversation(s) active today", sessions_today.len()),
                format!("{} active goal(s)", active_goals.len()),
                format!("{} goal(s) completed today", completed_today.len()),
            ];
            Ok(json!({
                "date": today.to_string(), "sessions_today": sessions_today, "active_goals": active_goals,
                "completed_goals_today": completed_today, "facts": facts, "conversations": conversations,
                "recent_conversations": conversations, "unrepresented_expert_contexts": [],
                "needs_attention": !attention_list.is_empty(), "attention_items": attention_list, "has_more_conversations": false,
                "next_conversation_offset": Value::Null, "queued_instances": [], "has_more_queued_instances": false
            }))
        },
        "agent_room" => dispatch_agent_room_command(store, suite, args),
        "host_expert_template_operation" | "native_expert_host_operation" => dispatch_expert_template_command(suite, args),
        "conversation_plan" => {
            let inner = args.val_any(&["command", "input"]).unwrap_or(args);
            let id = pick_str(&[inner, args], &["conversation_id", "id"]).ok_or(("invalid_argument", "missing conversation_id".into()))?;
            let (op, payload) = extract_sub_command(args);
            let layers = [payload, inner, args];
            if matches!(op, "save" | "upsert") || pick_val(&layers, &["todos", "plan"]).is_some() {
                let expected_rev = pick_val(&layers, &["expected_revision", "__envelope_expected_revision"])
                    .map(|v| v.as_u64().ok_or(("invalid_argument", "invalid expected_revision".to_owned()))).transpose()?
                    .or_else(|| (op == "save").then_some(0));
                return crate::runtime_state::change_plan(
                    store,
                    id,
                    nola_engine::planning::PlanChange::Save {
                        todos: pick_val(&layers, &["todos", "plan"]).cloned().unwrap_or_else(|| json!([])),
                        sop: pick_val(&[payload, inner], &["sop"]).cloned().unwrap_or(Value::Null),
                        updated_at_ms: pick_i64(&layers, &["updated_at_ms"]).unwrap_or_else(now_ms), expected: expected_rev,
                        mode: pick_bool(&[payload, inner], &["plan_mode", "enabled"]),
                    },
                );
            }
            if op == "clear" || op == "delete" {
                crate::runtime_state::change_plan(store, id, nola_engine::planning::PlanChange::Clear)?;
                return Ok(json!({"ok": true, "conversation_id": id, "plan": Value::Null}));
            }
            if op == "get" && pick_str(&layers, &["view"]) == Some("progress") {
                return store.with_read_snapshot(|view| {
                    let session = crate::runtime_state::session_in_snapshot(view, id)?;
                    let owner = session.as_ref().map_or(id, |s| s.id.as_str());
                    Ok(nola_engine::planning::session_todos_snapshot(view, owner)?.progress(id))
                }).storage_err();
            }
            let existing_opt = store.get_kv(&format!("plan:{id}")).storage_err()?.filter(|v| !v.is_null());
            if op == "get" { return Ok(existing_opt.unwrap_or(Value::Null)); }
            Ok(json!({
                "conversation_id": id, "plan": existing_opt.unwrap_or_else(|| load_session_plan(store, id)),
                "todos": load_session_todos(store, id)
            }))
        },
        "load_goal_control_observation" => {
            let goal_id = args.str_any(&["goal_id", "id"]);
            let conv_id = args.str_any(&["conversation_id"]);
            if let Some(owner) = conv_id {
                if args["view"] == "instruction" {
                    // Foreground wake checks never submit controls or create receipts.
                    return crate::conversation_goals::wake_instruction(store, owner, goal_id).storage_err();
                }
                return crate::conversation_goals::observation(store, owner, goal_id).storage_err();
            }
            let Some(id) = goal_id else { return Ok(Value::Null); };
            if let Some((owner, _)) = store.with_read_snapshot(|view| view.goal_binding(id)).storage_err()? {
                return crate::conversation_goals::observation(store, &owner, goal_id).storage_err();
            }
            let found = store.get_module_record::<GoalRecord>("goal", id).storage_err()?;
            let Some(goal) = found else { return Ok(Value::Null); };
            let status_str = match goal.status {
                GoalStatus::Pending => "pending",
                GoalStatus::Running => "running",
                GoalStatus::Paused => "paused",
                GoalStatus::Completed => "completed",
                GoalStatus::Failed => "failed",
            };
            Ok(json!({
                "goal_id": goal.id, "conversation_id": conv_id, "control_token": format!("goal-ctrl:{}", goal.id), "status": status_str,
                "can_submit": matches!(goal.status, GoalStatus::Pending | GoalStatus::Completed | GoalStatus::Failed),
                "can_pause": matches!(goal.status, GoalStatus::Running), "can_resume": matches!(goal.status, GoalStatus::Paused),
                "can_cancel": matches!(goal.status, GoalStatus::Pending | GoalStatus::Running | GoalStatus::Paused), "goal": goal
            }))
        },
        "step_goal" => {
            let goal_id_opt = args.str_any(&["goal_id", "id"]).filter(|s| !s.trim().is_empty());
            if let Some(conv_id) = args.str_non_empty(&["conversation_id"]) {
                if goal_id_opt.is_none() || args["control"].is_object() {
                    return crate::conversation_goals::step_device(store, suite, conv_id, args);
                }
            }
            let goal_id = goal_id_opt.ok_or(("invalid_argument", "missing 'goal_id'".into()))?;
            if store.with_read_snapshot(|view| view.goal_binding(goal_id)).storage_err()?.is_some() {
                return Err(("conflict","goal_ownership_mismatch".into()));
            }
            let mut goal = suite.get_record::<nola_modules::ExtendedGoalRecord>("goal", goal_id).storage_err()?
                .ok_or(("not_found", format!("goal '{goal_id}' not found")))?;
            let action = args.str_or(&["action", "status", "transition"], "advance");
            goal.status = match action.trim().to_ascii_lowercase().as_str() {
                "start" | "run" | "running" | "resume" => GoalStatus::Running,
                "pause" | "paused" => GoalStatus::Paused,
                "complete" | "completed" | "finish" | "done" => GoalStatus::Completed,
                "fail" | "failed" | "abort" | "cancel" | "cancelled" | "canceled" => GoalStatus::Failed,
                "reset" | "pending" => GoalStatus::Pending,
                "advance" | "step" => match goal.status {
                    GoalStatus::Pending | GoalStatus::Paused => GoalStatus::Running,
                    GoalStatus::Running => GoalStatus::Completed,
                    other => other,
                },
                other => { return Err(("invalid_argument", format!("unsupported goal transition '{other}'"))); }
            };
            if let Some(note) = args.str_any(&["note", "progress_note"]).filter(|s| !s.trim().is_empty())
            { goal.progress_notes.push(note.to_string()); }
            goal.lease_until_ms = None;
            goal.next_retry_at_ms = None;
            goal.needs_user_question = None;
            goal.updated_at_ms = now_ms().max(goal.updated_at_ms.saturating_add(1));
            suite.upsert_record("goal", &goal.id, &goal).storage_err()?;
            Ok(json!({"ok": true, "goal": goal}))
        },
        "list_open_user_input_waits" => {
            let conv_id = args.str_any(&["conversation_id"]);
            let mut waits: Vec<Value> = conv_id.and_then(|cid| store.get_kv(&format!("open_waits:{cid}")).ok().flatten())
                .and_then(|v| v.as_array().cloned()).unwrap_or_default().into_iter()
                .filter(|w| conv_id.is_none_or(|cid| w.str_any(&["conversation_id"]) == Some(cid))
                    && w.pointer("/wait/state/type").and_then(Value::as_str).map_or(true, |s| s == "open")).collect();
            if let Some(cid) = conv_id {
                let mut seen: std::collections::HashSet<String> = waits.iter()
                    .filter_map(|w| w.str_any(&["wait_id", "request_id", "id"]).map(ToString::to_string)).collect();
                for item in crate::shared_conversation_runtime().interactions().pending_for_conversation(cid) {
                    if let nola_engine::PendingInteractionView::UserQuestion {
                        request_id, conversation_id, run_id, question, options, created_at_ms, expires_at_ms, } = item {
                        if seen.insert(request_id.clone()) { waits.push(json!({
                        "wait_id": request_id, "request_id": request_id, "conversation_id": conversation_id,
                        "run_id": run_id, "question": question, "options": options,
                        "created_at_ms": created_at_ms, "expires_at_ms": expires_at_ms,
                        "wait": {"wait_id": request_id, "request_id": request_id, "state": {"type": "open"}} })); }
                    }
                }
            }
            Ok(Value::Array(waits))
        },
        "respond_to_conversation_wait" => {
            let input = args.get("input").unwrap_or(args);
            let raw_conv_id = pick_str_non_empty(&[input, args], &["conversation_id", "id"])
                .ok_or(("invalid_argument", "missing conversation_id".into()))?;
            let conv_id = crate::runtime_state::resolve_canonical_session_id(store, raw_conv_id);
            let wait_id = pick_str_non_empty(&[input, args], &["wait_id", "request_id", "id"]).unwrap_or("");
            let answer = pick_str(&[input, args], &["answer", "text", "response"]).map(ToString::to_string);
            let decision_lc = pick_str(&[input, args], &["decision"]).map(|d| d.trim().to_ascii_lowercase());
            let allow_bool = input.bool_any(&["allow", "approved"]).or_else(|| args.bool_any(&["allow", "approved"])).or_else(|| {
                decision_lc.as_deref().map(|d| matches!(d,
                    "allow" | "allow_once" | "allow_conversation" | "allow_session" | "allow_always" | "approve" | "approved" | "yes" | "true"))
            });
            let scope = pick_str(&[input, args], &["scope"]).unwrap_or_else(|| match decision_lc.as_deref() {
                Some("allow_always") => "always",
                Some("allow_conversation" | "allow_session") => "session",
                _ => "once",
            });
            let interactions = crate::shared_conversation_runtime().interactions();
            let mut resolved = false;
            if !conv_id.is_empty() && !wait_id.is_empty() {
                if let Some(allow) = allow_bool {
                    let resolution = nola_engine::runtime::ApprovalResolution::from_allow_and_scope(allow, scope);
                    resolved = interactions.resolve_approval(&conv_id, wait_id, resolution);
                }
                if !resolved { resolved = interactions.resolve_question(Some(&conv_id), wait_id, answer); }
                if !resolved && allow_bool.is_none() {
                    resolved = interactions.resolve_approval(&conv_id, wait_id, nola_engine::runtime::ApprovalResolution::Deny);
                }
            }
            if resolved && !conv_id.is_empty() && !wait_id.is_empty() {
                let kv_key = format!("open_waits:{conv_id}");
                if let Ok(Some(Value::Array(items))) = store.get_kv(&kv_key) {
                    let remaining: Vec<Value> = items.into_iter()
                        .filter(|item| item.str_or(&["wait_id", "request_id", "id"], "") != wait_id).collect();
                    let _ = store.set_kv(&kv_key, &Value::Array(remaining));
                }
            }
            Ok(json!({"ok": resolved, "accepted": resolved, "resolved": resolved, "conversation_id": conv_id, "wait_id": wait_id}))
        },
        "request_run_cancellation" => {
            let input = args.get("input").unwrap_or(args);
            if input.get("expected_run_id").is_some() { return host_run::request_cancellation(store, input); }
            let raw_conv_id = pick_str_non_empty(&[input, args], &["conversation_id", "id"])
                .ok_or(("invalid_argument", "missing conversation_id".into()))?;
            let conv_id = crate::runtime_state::resolve_canonical_session_id(store, raw_conv_id);
            let _ = store.set_kv(&format!("cancel_requested:{conv_id}"), &json!({"requested_at_ms": now_ms()}));
            clear_active_run(store, &conv_id);
            let cancelled = crate::shared_conversation_runtime().request_cancel(&conv_id);
            Ok(json!({"ok": true, "cancelled": cancelled, "conversation_id": conv_id}))
        },
        "resolve_chat_model" => {
            if args.get("candidates").is_some() || args.get("intent").is_some() { return Ok(resolve_chat_model_from_candidates(store, args)); }
            let cfg = crate::config::load_active_config(store);
            let source = args.str_non_empty(&["connection_id", "selected_model_source"]);
            let model = args.str_non_empty(&["model_id", "model"]);
            let route = if source.is_some() && model.is_none() {
                cfg.selected_route(source, None)
            } else {
                crate::model_control::routing::chat_route(store, &cfg, source, model)
            };
            match route {
                Ok(route) => Ok(json!({
                    "kind": "resolved", "resolved": true, "connection_id": route.connection_id,
                    "model_id": route.model, "protocol": route.protocol.as_str(), "endpoint": route.endpoint,
                    "context_window": route.context_window, "max_output_tokens": route.max_output_tokens,
                    "reasoning_effort": route.reasoning_effort, "capabilities": route.capabilities
                })),
                Err(msg) => Ok(json!({"kind": "unavailable", "resolved": false, "error": msg})),
            }
        },
        "resolve_model_reasoning" => {
            let supports_reasoning = args.bool_any(&["supports_reasoning"]).unwrap_or(false);
            let output_limit = args.u64_any(&["output_limit"]);
            let declaration = args.get("declaration").filter(|v| !v.is_null());
            let requested = args.get("requested").filter(|v| !v.is_null());
            let tier = args.str_non_empty(&["tier"]);

            let mut declared_budgets: Option<[u64; 3]> = None;
            let mut declared_efforts: Vec<String> = Vec::new();
            let mut declared_control: Option<&str> = None;
            if let Some(decl) = declaration {
                let control = decl.str_or(&["control"], "automatic");
                declared_control = Some(control);
                if control == "budget" {
                    if let Some(b_arr) = decl.get("budgets").filter(|v| !v.is_null()) {
                        let arr = b_arr.as_array().ok_or(("invalid_argument", "reasoning budgets declaration must be a 3-element ascending array".into()))?;
                        if arr.len() != 3 {
                            return Err(("invalid_argument", "reasoning budgets declaration must contain exactly 3 budgets".into()));
                        }
                        let mut b = [0u64; 3];
                        for (i, slot) in b.iter_mut().enumerate() {
                            *slot = arr[i].as_u64().ok_or(("invalid_argument", "reasoning budget must be a positive integer".into()))?;
                        }
                        if b[0] == 0 || !(b[0] < b[1] && b[1] < b[2]) {
                            return Err(("invalid_argument", "reasoning budgets must be positive and strictly ascending".into()));
                        }
                        declared_budgets = Some(b);
                    } else { declared_budgets = Some([1024, 4096, 8192]); }
                } else if control == "effort" {
                    declared_efforts = decl.arr_any(&["efforts"]).into_iter().flatten()
                        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)).collect();
                }
            }
            if !supports_reasoning {
                if requested.is_some() || (matches!(declared_control, Some("budget" | "effort")) && tier.is_some()) {
                    return Err(("invalid_argument", "selected model does not support reasoning".into()));
                }
                return Ok(json!({"selection": Value::Null}));
            }
            let validate_budget = |tokens: u64| -> Result<(), (&'static str, String)> {
                if tokens == 0 { return Err(("invalid_argument", "reasoning budget must be greater than zero".into())); }
                if let Some(limit) = output_limit.filter(|&l| tokens >= l) {
                    return Err(("invalid_argument", format!("reasoning budget ({tokens}) must be strictly less than output limit ({limit})")));
                }
                Ok(())
            };
            if let Some(req_val) = requested {
                return match req_val.str_or(&["kind"], "") {
                    "budget" => {
                        let tokens = req_val.u64_any(&["tokens"]).ok_or(("invalid_argument", "missing reasoning budget tokens".into()))?;
                        validate_budget(tokens)?;
                        Ok(json!({"selection": {"kind": "budget", "tokens": tokens}}))
                    }
                    "effort" => {
                        let value = req_val.req_str_non_empty(&["value"], "invalid_argument", "missing reasoning effort value")?;
                        if !declared_efforts.is_empty() && !declared_efforts.iter().any(|e| e == value) {
                            return Err(("invalid_argument", format!("reasoning effort '{value}' is not declared by this model")));
                        }
                        Ok(json!({"selection": {"kind": "effort", "value": value}}))
                    }
                    _ => match req_val.as_str() {
                        Some(s) if s.eq_ignore_ascii_case("automatic") => Ok(json!({"selection": Value::Null})),
                        Some(s) if s.parse::<u64>().is_ok() => {
                            let tokens = s.parse::<u64>().unwrap();
                            validate_budget(tokens)?;
                            Ok(json!({"selection": {"kind": "budget", "tokens": tokens}}))
                        }
                        Some(s) => Ok(json!({"selection": {"kind": "effort", "value": s}})),
                        None => Err(("invalid_argument", "unsupported reasoning selection request".into())),
                    },
                };
            }
            if let Some(t) = tier {
                let tier_lower = t.to_ascii_lowercase();
                if declared_control == Some("budget") {
                    let budgets = declared_budgets.unwrap_or([1024, 4096, 8192]);
                    let tokens = match tier_lower.as_str() {
                        "concise" | "low" | "minimal" => budgets[0],
                        "balanced" | "medium" => budgets[1],
                        "detailed" | "high" | "max" => budgets[2],
                        other => return Err(("invalid_argument", format!("unsupported reasoning tier '{other}'"))),
                    };
                    validate_budget(tokens)?;
                    return Ok(json!({"selection": {"kind": "budget", "tokens": tokens}}));
                }
                if declared_control == Some("effort") {
                    let effort_rank = |e: &str| match e.to_ascii_lowercase().as_str() {
                        "none" => 0, "minimal" => 1, "low" => 2, "medium" => 3, "high" => 4, "xhigh" => 5, "max" => 6, _ => 10usize,
                    };
                    let mut efforts = if declared_efforts.is_empty() { vec!["low".into(), "medium".into(), "high".into()] } else { declared_efforts };
                    efforts.sort_by_key(|e| effort_rank(e));
                    efforts.dedup();
                    let active_efforts: Vec<String> = efforts.iter().filter(|e| !e.eq_ignore_ascii_case("none")).cloned().collect();
                    let pool = if active_efforts.is_empty() { &efforts } else { &active_efforts };
                    let chosen = match tier_lower.as_str() {
                        "concise" | "low" | "minimal" => pool.first().cloned(),
                        "balanced" | "medium" => pool.iter().find(|e| e.eq_ignore_ascii_case("medium")).cloned()
                            .or_else(|| if pool.len() == 2 { Some(pool[0].clone()) } else { pool.get(pool.len() / 2).cloned() }),
                        "detailed" | "high" | "max" => pool.last().cloned(),
                        other => return Err(("invalid_argument", format!("unsupported reasoning tier '{other}'"))),
                    }.ok_or(("invalid_argument", "no declared reasoning efforts".into()))?;
                    return Ok(json!({"selection": {"kind": "effort", "value": chosen}}));
                }
            }
            Ok(json!({"selection": Value::Null}))
        },
        "resolve_remote_model_profile" => resolve_remote_model_profile(store, args),
        "read_ui_capability" => Ok(json!({
            "supported": true,
            "catalog_id": DEFAULT_CATALOG_ID,
            "catalog_digest": catalog_digest(),
            "max_surfaces_per_conversation": MAX_ACTIVE_SURFACES_PER_CONVERSATION,
            "model_tool": {
                "name": "intelligent_ui",
                "mode": "inline_jsx",
                "enabled": true
            },
            "descriptor": {
                "id": "render_ui",
                "title": "Render UI",
                "route": "tool",
                "availability": "available",
                "exposure": "visible",
                "input_schema": {"type": "object"},
                "output_policy": {
                    "preview_char_limit": 4000,
                    "persist_full_output": true,
                    "allow_artifacts": true
                },
                "supports_streaming": false,
                "parallelism": "serial",
                "cancellation": "cooperative",
                "replay_safety": "recoverable"
            }
        })),
        "session_create" | "create_conversation" => {
            let input = args.get("input").unwrap_or(args);
            let created_at_ms = pick_i64(&[input, args], &["created_at_ms"]).unwrap_or_else(now_ms);
            let updated_at_ms = pick_i64(&[input, args], &["updated_at_ms"]).unwrap_or(created_at_ms);
            let id = pick_str_non_empty(&[input, args], &["id", "conversation_id"]).map(ToString::to_string).unwrap_or_else(new_id);
            let wrap_sess = |sess: &Session, created: bool| {
                let conv_json = crate::web_api::session_to_conversation_json(store, sess);
                let mut val = serde_json::to_value(sess).unwrap_or(json!({}));
                if let Some(obj) = val.as_object_mut() {
                    obj.insert("created".into(), json!(created));
                    obj.insert("initial_configuration_revision".into(), if created { conv_json["configurationRevision"].clone() } else { Value::Null });
                    obj.insert("conversation".into(), conv_json);
                }
                val
            };
            let mut s = Session {
                id, title: pick_str(&[input, args], &["title"]).unwrap_or("New conversation").to_string(),
                workspace_root: pick_str(&[input, args], &["workspace_root"]).map(ToString::to_string)
                .unwrap_or_else(|| suite.workspace_root.display().to_string()),
                model_connection: pick_str_non_empty(&[input, args], &["selected_model_source", "selectedModelSource"]).map(str::to_owned),
                model_id: pick_str_non_empty(&[input, args], &["selected_model_id", "selectedModelId"]).map(str::to_owned),
                created_at_ms, updated_at_ms,
            };
            let mut settings = input.get("settings_json").or_else(|| args.get("settings_json")).filter(|v| !v.is_null())
                .map(|raw| parse_json_or_val(raw).unwrap_or_else(|| raw.clone()));
            match &mut settings {
                Some(Value::Object(fields)) => {
                    crate::conversation_model::Selections::default().absorb(store, &mut s, fields);
                }
                None => {
                    let mut fields = serde_json::Map::new();
                    crate::conversation_model::Selections::default().absorb(store, &mut s, &mut fields);
                    if !fields.is_empty() { settings = Some(Value::Object(fields)); }
                }
                Some(_) => {}
            }
            // The directory must never expose a half-configured conversation.
            // Preserve session_create's explicit upsert contract.
            let existing = store.with_write_tx(|tx| {
                if cmd_type == "create_conversation" {
                    let existing = crate::runtime_state::session_in_snapshot(&tx.snapshot(), &s.id)?;
                    if existing.is_some() { return Ok(existing); }
                    if tx.conversation_deleted(&s.id)? {
                        return Err(nola_store::StoreError::Conflict("Conversation was deleted".into()));
                    }
                }
                tx.upsert_session(&s)?;
                if let Some(settings) = &settings {
                    conversation_access::initialize_settings(tx, &s.id, settings)?;
                }
                Ok(None)
            }).map_err(|error| match error {
                nola_store::StoreError::Conflict(reason) => ("conflict", reason),
                other => ("storage_error", other.to_string()),
            })?;
            match existing {
                Some(existing) => Ok(wrap_sess(&existing, false)),
                None => Ok(wrap_sess(&s, true)),
            }
        },
        "rename_conversation" => {
            let input = args.get("input").unwrap_or(args);
            let id = pick_str(&[input, args], &["conversation_id", "id"]).ok_or(("invalid_argument", "missing conversation_id".into()))?;
            let source = pick_str(&[input, args], &["title_source", "titleSource"]).unwrap_or("manual");
            let title = pick_str(&[input, args], &["title"]);
            if title.is_none() && source != "first_message" { return Err(("invalid_argument", "missing title".into())); }
            let mut edit = crate::runtime_state::TitleEdit {
                source, owner: pick_str(&[input, args], &["first_message_id"]), updated_at_ms: pick_i64(&[input, args], &["updated_at_ms"]),
                expected: args.get("__envelope_expected_revision").or_else(|| input.get("expected_revision"))
                .or_else(|| args.get("expected_revision")).and_then(Value::as_u64), receipt: None,
            };
            let (sess, _) = crate::runtime_state::configure_with_settings(
                store, &crate::shared_conversation_runtime(), id, &json!({"title": title}), None, None, Some(&mut edit),
            ).map_err(|(code, detail)| match code {
                "conversation_not_found" => ("not_found", format!("conversation '{id}' not found")),
                _ => (code, detail),
            })?;
            if title.is_none() && edit.receipt.is_none() { return Ok(Value::Null); }
            let (merged_settings_str, next_rev) = edit.receipt.ok_or(("storage_error", "missing title receipt".to_owned()))?;
            append_projection_event(store, &sess.id, json!({"type": "set_title", "title": sess.title, "revision": next_rev}));
            append_projection_event(store, "__conversations__", json!({"type": "invalidate_projection", "revision": next_rev}));
            if title.is_none() { return Ok(json!({"title": sess.title, "revision": next_rev, "__committed_revision": next_rev})); }
            let mut conv_json = crate::web_api::session_to_conversation_json(store, &sess);
            let settings = crate::bot_conversation::settings_from_header(store, &conv_json, Some(merged_settings_str));
            let meta = store.get_kv(&crate::web_api::session_meta_key(&sess.id)).storage_err()?.unwrap_or_default();
            let settings = crate::conversation_model::projected_settings(store, &sess.id, &meta, settings);
            if let Some(obj) = conv_json.as_object_mut() {
                obj.insert("settings_json".into(), json!(settings));
                obj.insert("revision".into(), json!(next_rev));
                obj.insert("__committed_revision".into(), json!(next_rev));
            }
            Ok(conv_json)
        },
        "patch_conversation_configuration" | "select_conversation_execution" => {
            let input = args.get("input").unwrap_or(args);
            let id = pick_str(&[input, args], &["conversation_id", "id"]).ok_or(("invalid_argument", "missing conversation_id".into()))?;
            // Merge input + optional patch_json / patch / selection into one flat map.
            let mut merged = serde_json::Map::new();
            if let Some(obj) = input.as_object() { for (k, v) in obj { merged.insert(k.clone(), v.clone()); } }
            for subkey in ["patch_json", "patch", "selection"] {
                if let Some(Value::Object(map)) = input.get(subkey).or_else(|| args.get(subkey)).and_then(parse_json_or_val) {
                    merged.extend(map);
                }
            }
            let effective = Value::Object(merged);

            let mut patch = json!({});
            for (field, aliases) in [
                ("executionBackend", &["execution_backend", "executionBackend"][..]),
                ("selectedModelSource", &["selected_model_source", "selectedModelSource", "model_connection", "connection_id"][..]),
                ("selectedModelId", &["selected_model_id", "selectedModelId", "model_id"][..]),
                ("reasoningEffort", &["reasoning_effort", "reasoningEffort"][..]),
                ("title", &["title"][..]),
                ("workspace_root", &["workspace_root"][..]),
            ] { if let Some(raw) = effective.str_any(aliases) { if field != "title" || !raw.trim().is_empty() { patch[field] = json!(raw); } } }
            if let Some(selection) = input.get("selection").or_else(|| args.get("selection")) {
                match selection["kind"].as_str() {
                    Some("inherit") => patch["selectedModelId"] = Value::Null,
                    Some("host") if selection["binding"].is_object() => {
                        patch["selectedModelId"] = Value::Null;
                        patch["selectedModelSource"] = json!("");
                    }
                    _ => {}
                }
            }
            if let Some(expected) = pick_i64(&[input, args], &["expected_revision", "expectedRevision"]) {
                patch["expectedRevision"] = json!(expected);
            }
            if let Some(pin) = effective.bool_any(&["is_pinned", "isPinned"]) { patch["isPinned"] = json!(pin); }
            if let Some(archived) = effective.bool_any(&["is_archived", "isArchived"]) { patch["isArchived"] = json!(archived); }
            if let Some(mode) = effective.bool_any(&["plan_mode", "planMode"]) { patch["planMode"] = json!(mode); }
            let settings = effective.get("settings_json").and_then(|raw| match raw.as_str() {
                Some(text) => serde_json::from_str::<Value>(text).ok(),
                None => Some(raw.clone()),
            });
            let permissions = ["permission_profile", "permissionProfile", "permissionModeRawValue"];
            if let Some(profile) = effective.val_any(&permissions).or_else(|| effective.get("profile"))
                .or_else(|| settings.as_ref()?.val_any(&permissions))
            { patch["permissionProfile"] = profile.clone(); }
            // Tidying the list must not move the conversation to the top of it.
            let shelf_only = effective.bool_any(&["isPinned", "is_pinned", "isArchived", "is_archived"]).is_some()
                && effective.as_object().is_some_and(|fields| fields.keys().all(|key| matches!(
                    key.as_str(), "conversation_id" | "id" | "expected_revision" | "updated_at_ms"
                        | "patch_json" | "patch" | "isPinned" | "is_pinned" | "isArchived" | "is_archived" | "type"
                )));
            patch["shelfOnly"] = json!(shelf_only);
            // A native client names the model by profile, in the selection or in its settings.
            let named = |raw: Option<&Value>| raw.and_then(parse_json_or_val)?.get("modelSelectionID").cloned();
            let requested = match input.get("selection").or_else(|| args.get("selection")) {
                Some(selection) => match selection["kind"].as_str() {
                    Some("model") => selection.str_any(&["model_id", "id"]).map(|name| json!(name)),
                    Some("host" | "inherit") => Some(Value::Null),
                    _ => None,
                },
                None => None,
            }.or_else(|| named(pick_val(&[input, args], &["patch_json", "patch"])))
                .or_else(|| named(effective.get("settings_json").filter(|v| !v.is_null())));
            let keep_name = match &requested {
                Some(name) => {
                    let canonical = resolve_canonical_session_id(store, id);
                    Some(crate::conversation_model::native_edit(store, &canonical, name.as_str(), &mut patch)?)
                }
                None => None,
            };
            let mut update = |fields: &mut serde_json::Map<String, Value>| {
                let mut settings_map = fields.clone();
                if let Some(Value::Object(map)) = effective.get("settings_json").filter(|v| !v.is_null()).and_then(parse_json_or_val) {
                    settings_map.extend(map);
                }
                // Handle `select_conversation_execution` selection variants explicitly.
                if let Some(selection_obj) = input.get("selection").or_else(|| args.get("selection")).and_then(|v| v.as_object())
                {
                    match selection_obj.str_any(&["kind"]) {
                        Some("model") => {
                            if let Some(mid) = selection_obj.str_any(&["model_id", "id"])
                            {
                                settings_map.remove("executionHostBinding");
                                settings_map.insert("modelSelectionID".into(), json!(mid));
                                if let Some(params) = selection_obj.get("parameters").filter(|v| !v.is_null())
                                {
                                    let mut mo = settings_map.get("modelOverrides").and_then(|v| v.as_object()).cloned().unwrap_or_default();
                                    mo.insert(mid.to_string(), params.clone());
                                    settings_map.insert("modelOverrides".into(), Value::Object(mo));
                                }
                                if let Some(pres) = selection_obj.get("presentation").filter(|v| !v.is_null())
                                {
                                    let mut cmp = settings_map.get("clientModelPresentation").and_then(|v| v.as_object()).cloned()
                                        .unwrap_or_default();
                                    cmp.insert(mid.to_string(), pres.clone());
                                    settings_map.insert("clientModelPresentation".into(), Value::Object(cmp));
                                }
                            }
                        }
                        Some("host") => {
                            if let Some(binding) = selection_obj.get("binding").filter(|v| v.is_object()) {
                                settings_map.insert("executionHostBinding".into(), binding.clone());
                                settings_map.remove("modelSelectionID");
                            }
                            if let Some(presentation) = selection_obj.get("presentation").filter(|v| v.is_object()) {
                                let mut clients = settings_map.get("clientModelPresentation")
                                    .and_then(Value::as_object).cloned().unwrap_or_default();
                                clients.insert("execution-host".into(), presentation.clone());
                                settings_map.insert("clientModelPresentation".into(), Value::Object(clients));
                            }
                            if let Some(host) = selection_obj.str_any(&["execution_host", "host"])
                            { settings_map.insert("executionHostRawValue".into(), json!(host)); }
                            if let Some(params) = selection_obj.get("parameters").filter(|v| !v.is_null())
                            { settings_map.insert("clientHostParameters".into(), params.clone()); }
                        }
                        Some("inherit") => {
                            settings_map.remove("executionHostBinding");
                            settings_map.remove("modelSelectionID");
                        }
                        Some("location") => {
                            if let Some(host) = selection_obj.str_any(&["execution_host"])
                            { settings_map.insert("executionHostRawValue".into(), json!(host)); }
                        }
                        _ => {}
                    }
                }
                if let Some(host) = pick_str(&[input, args], &["execution_host"])
                { settings_map.insert("executionHostRawValue".into(), json!(host)); }
                // Apply patch_json / patch object recursively (RFC 7396 merge patch:
                // nested objects merge recursively and null values remove keys while preserving
                // an empty parent map if nested keys are cleared).
                if let Some(Value::Object(map)) = pick_val(&[input, args], &["patch_json", "patch"]).and_then(parse_json_or_val) {
                    fn apply_sparse_patch(target: &mut serde_json::Map<String, Value>, patch: serde_json::Map<String, Value>) {
                        for (k, v) in patch {
                            if v.is_null() {
                                target.remove(&k);
                            } else if let Value::Object(child_patch) = v {
                                let mut child = target.get(&k).and_then(Value::as_object).cloned().unwrap_or_default();
                                apply_sparse_patch(&mut child, child_patch);
                                target.insert(k, Value::Object(child));
                            } else { target.insert(k, v); }
                        }
                    }
                    apply_sparse_patch(&mut settings_map, map);
                }
                // Only the validated control path may change permission mirrors.
                for key in permissions {
                    settings_map.remove(key);
                    if let Some(value) = fields.get(key) { settings_map.insert(key.into(), value.clone()); }
                }
                if keep_name == Some(false) { crate::conversation_model::drop_name(&mut settings_map); }
                *fields = settings_map;
            };
            let (sess, next_cfg) = match crate::runtime_state::configure_with_settings(
                store, &crate::shared_conversation_runtime(), id, &patch, None, Some(&mut update), None,
            ) {
                Ok(result) => result,
                Err(("revision_conflict", detail)) => return serde_json::from_str(&detail).map_err(|_| ("revision_conflict", detail)),
                Err(("conversation_not_found", _)) => return Err(("not_found", format!("conversation '{id}' not found"))),
                Err(("invalid_permission_profile", message)) => return Err(("invalid_command", message)),
                Err(error) => return Err(error),
            };
            invalidate_conv_and_list(store, &sess.id, next_cfg);
            let mut conv_json = crate::web_api::session_to_conversation_json(store, &sess);
            let merged_settings_str = context::settings_with_header(store, &sess.id, &conv_json).unwrap_or_default();
            let settings_map = serde_json::from_str::<serde_json::Map<String, Value>>(&merged_settings_str).storage_err()?;
            if let Some(obj) = conv_json.as_object_mut() {
                for (k, v) in &settings_map { obj.insert(k.clone(), v.clone()); }
                obj.insert("settings_json".into(), json!(merged_settings_str));
                obj.insert("configurationRevision".into(), json!(next_cfg));
                obj.insert("configuration_revision".into(), json!(next_cfg));
            }
            Ok(json!({
                "status": "committed", "snapshot": conv_json, "configuration_revision": next_cfg,
                "settings_json": merged_settings_str, "conversation": conv_json
            }))
        },
        "session_delete" | "delete_conversation" => {
            let id = args.req_str(&["id", "conversation_id"], "invalid_argument", "missing 'id'")?;
            let rt = crate::shared_conversation_runtime();
            crate::runtime_state::delete_conversation_control_state(store, &rt, id).map_err(crate::continuity::map_storage)?;
            Ok(json!({"deleted": id, "ok": true}))
        },
        "events_after" => {
            let raw_scope = args.str_or(&["scope", "conversation_id"], "");
            let eff_scope = if raw_scope.is_empty() { String::new() } else { resolve_canonical_session_id(store, raw_scope) };
            match store.events_after(&eff_scope, args.i64_any(&["after_seq"]).unwrap_or(0), 200).storage_err()? {
                EventPage::Events(ev) => Ok(json!({"status": "ok", "events": ev})),
                EventPage::ResyncRequired { earliest_retained_seq, latest_seq } => Ok(json!({
                    "status": "resync_required", "earliest_retained_seq": earliest_retained_seq, "latest_seq": latest_seq
                })),
            }
        },
        "changes_since" => crate::change_feed::command(store, args),
        "conversation_preview" => {
            let id = resolve_canonical_session_id(store, args.str_any(&["conversation_id"]).unwrap_or(""));
            Ok(json!({"preview": crate::web_api::conversation_preview_text(store, &id)}))
        },
        "projection_cursor_wait" => dispatch_projection_cursor_wait(store, args),
        "projection_event_suffix" => dispatch_projection_event_suffix(store, args),
        "media_model_choices" => Ok(crate::media_generation::choices(store, &crate::config::load_active_config(store), crate::continuity::locale(args.str_non_empty(&["locale"])))),
        "get_product_setting" => {
            let input = args.get("input").unwrap_or(args);
            let key = pick_str(&[input, args], &["key"]).ok_or(("invalid_argument", "missing 'key'".into()))?;
            Ok(match load_product_setting_entry(store, key)? {
                Some((val, val_json, rev, updated_at_ms)) => json!({"key": key, "value_json": val_json, "value": val, "revision": rev, "updated_at_ms": updated_at_ms}),
                None if key == crate::config::PRODUCT_SETTING_SUBAGENT_ROUTING => {
                    let cfg = crate::config::load_active_config(store);
                    let val = crate::config::subagent_routing_setting_value(&cfg.llm);
                    let val_json = serde_json::to_string(&val).unwrap_or_else(|_| "{}".into());
                    json!({"key": key, "value_json": val_json, "value": val, "revision": 0, "updated_at_ms": 0})
                }
                None if key == crate::config::PRODUCT_SETTING_IMAGE_MODEL => {
                    let cfg = crate::config::load_active_config(store);
                    let val = crate::config::image_model_setting_value(&cfg.llm);
                    let val_json = serde_json::to_string(&val).unwrap_or_else(|_| "{}".into());
                    json!({"key": key, "value_json": val_json, "value": val, "revision": 0, "updated_at_ms": 0})
                }
                None if key == crate::config::PRODUCT_SETTING_VIDEO_MODEL => {
                    let cfg = crate::config::load_active_config(store);
                    let val = crate::config::video_model_setting_value(&cfg.llm);
                    let val_json = serde_json::to_string(&val).unwrap_or_else(|_| "{}".into());
                    json!({"key": key, "value_json": val_json, "value": val, "revision": 0, "updated_at_ms": 0})
                }
                None => Value::Null,
            })
        },
        "put_product_setting" => put_product_setting_impl(store, args, false),
        "put_product_setting_checked" => put_product_setting_impl(store, args, true),
        "delete_product_setting" => {
            let input = args.get("input").unwrap_or(args);
            let key = pick_str(&[input, args], &["key"]).ok_or(("invalid_argument", "missing 'key'".into()))?;
            let expected = pick_u64(&[input, args], &["expected_revision"]);
            crate::product_settings::write(store, key, None, expected, false, now_ms())
        },
        "assistant_defaults" => Ok(crate::product_settings::assistant_defaults(store)),
        "assistant_defaults_set" => crate::product_settings::patch_assistant_defaults(store, args, now_ms()),
        "get_conversation_system_sources" | "set_conversation_system_source" => {
            conversation_access::system_sources(store, args, cmd_type == "set_conversation_system_source")
        },
        "get_conversation_access" | "set_conversation_access" => {
            conversation_access::command(store, args, cmd_type == "set_conversation_access")
        },
        "security_policy_get" => to_json_val(&crate::security_policy::load_security_policy(store, &crate::config::load_active_config(store))),
        "security_policy_patch" => to_json_val(&crate::security_policy::patch_security_policy(store, args.get("input").unwrap_or(args))?),
        "security_policy_revoke_rule" => {
            let input = args.get("input").unwrap_or(args);
            to_json_val(&crate::security_policy::revoke_permission_rule(store, pick_str_non_empty(&[input, args], &["rule_id", "ruleId", "id"]))?)
        },
        "set_conversation_permission" => {
            let input = args.get("input").unwrap_or(args);
            let id = pick_str(&[input, args], &["conversation_id", "id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let raw_mode = pick_str(&[input, args], &["profile", "permission_mode", "mode", "permission_profile"])
                .ok_or(("invalid_argument", "missing 'permission_profile'".into()))?;
            let canonical_mode = PermissionProfile::parse_strict(raw_mode).map_err(|e| ("invalid_argument", e))?.as_canonical_str();
            let mut patch = json!({"permissionProfile": canonical_mode});
            if let Some(expected) = pick_i64(&[input, args], &["expected_revision", "expectedRevision"]) {
                patch["expectedRevision"] = json!(expected);
            }
            let (sess, next_cfg) = match crate::runtime_state::configure_session(
                store, &crate::shared_conversation_runtime(), id, &patch, None,
            ) {
                Ok(result) => result,
                Err(("conversation_not_found", _)) => return Ok(json!({"status": "not_found", "conversation_id": id})),
                Err(("revision_conflict", detail)) => return serde_json::from_str(&detail).map_err(|_| ("revision_conflict", detail)),
                Err(error) => return Err(error),
            };
            let mut conv_json = crate::web_api::session_to_conversation_json(store, &sess);
            let merged_settings_str = context::settings_with_header(store, &sess.id, &conv_json).unwrap_or_default();
            if let Some(obj) = conv_json.as_object_mut() {
                obj.insert("settings_json".into(), json!(merged_settings_str));
                obj.insert("configurationRevision".into(), json!(next_cfg));
                obj.insert("configuration_revision".into(), json!(next_cfg));
            }
            Ok(json!({
                "status": "committed", "snapshot": conv_json, "conversation": conv_json,
                "conversation_id": id, "permission_mode": canonical_mode,
                "permission_profile": canonical_mode, "configuration_revision": next_cfg, "ok": true
            }))
        },
        "truncate_conversation" => {
            let id = req_conv(args)?;
            let from_seq = args.i64_any(&["from_seq", "fromSeq"]).filter(|seq| *seq > 0)
                .ok_or(("invalid_argument", "a positive from_seq is required".into()))?;
            let deleted = store.truncate_events_from(id, from_seq).storage_err()?;
            Ok(json!({"ok": true, "conversation_id": id, "from_seq": from_seq, "deleted_events": deleted}))
        },
        "compact_conversation" => {
            let id = req_conv(args)?;
            let session = store.get_session(id).storage_err()?;
            let route = crate::conversation_model::context_route(store, None, session.as_ref());
            compact_session_now(store, None, route.as_ref(), id).map_err(|e| ("compaction_error", e))
        },
        "branch_conversation" => {
            let id = req_conv(args)?;
            let through = match crate::web_server::parse_message_boundary(args) {
                Ok(Some(b)) => Some(b),
                Ok(None) => args.i64_any(&["branch_seq", "message_seq", "boundary_seq"]).map(HistoryBoundary::Sequence),
                Err(code) => return Err(("invalid_argument", code.to_string())),
            };
            let sess = fork_conversation(store, id, through, args.str_or(&["title"], ""))?;
            Ok(json!({"conversation": crate::web_api::session_to_conversation_json(store, &sess)}))
        },
        "workspace_review" => {
            let id = args.str_or(&["conversation_id"], "workspace");
            let host_id = store.kv_str("host_id").unwrap_or_else(|| "local-host".into());
            let ws_root = if args.get("conversation_id").is_some_and(|v| !v.is_null()) {
                crate::turn_context::session_workspace(store, id, &suite.workspace_root)?
            } else {
                crate::turn_context::checked_workspace(&suite.workspace_root)?
            };
            Ok(crate::web_api::build_workspace_review(&host_id, id, &ws_root, crate::continuity::locale(args.str_non_empty(&["locale"]))))
        },
        "list_ui_surfaces" => {
            let conv_id = args.req_str(&["conversation_id"], "invalid_argument", "missing 'conversation_id'")?;
            Ok(serde_json::to_value(list_conversation_surfaces(store, conv_id)).unwrap_or_else(|_| json!([])))
        },
        "read_ui_surface_revision" => {
            let identity: UiSurfaceIdentity = serde_json::from_value(args.get("identity").cloned().unwrap_or(Value::Null))
                .map_err(|e| ("invalid_argument", format!("invalid identity: {e}")))?;
            let revision = args.u64_any(&["revision"]).ok_or(("invalid_argument", "missing 'revision'".into()))?;
            let snap = read_ui_surface_revision(store, &UiSurfaceRevisionRef { identity, revision }).map_err(|e| ("ui_surface_error", e))?;
            Ok(serde_json::to_value(snap).unwrap_or(Value::Null))
        },
        "read_ui_surface_changes" => {
            let identity: UiSurfaceIdentity = serde_json::from_value(args.get("identity").cloned().unwrap_or(Value::Null))
                .map_err(|e| ("invalid_argument", format!("invalid identity: {e}")))?;
            read_ui_surface_changes(store, &identity, args.u64_any(&["base_revision"])).map_err(|e| ("ui_surface_error", e))
        },
        "preview_ui_surface" => {
            let input: UiDraftPreviewInput = serde_json::from_value(args.get("input").unwrap_or(args).clone())
                .map_err(|e| ("invalid_argument", format!("invalid preview input: {e}")))?;
            Ok(serde_json::to_value(preview_ui_surface(store, &input).map_err(|e| ("ui_preview_error", e))?).unwrap_or(json!({})))
        },
        "submit_ui_interaction" => {
            let raw_input = args.get("input").unwrap_or(args);
            let submission_id = raw_input.str_any(&["submission_id"]).map(ToString::to_string);
            let interaction: UiInteraction = serde_json::from_value(raw_input.get("interaction").unwrap_or(raw_input).clone())
                .map_err(|e| ("invalid_argument", format!("invalid UI interaction: {e}")))?;
            let queue_key = format!("agent_cmd_queue:{}", interaction.identity.owner.conversation_id);
            let committed = commit_ui_submission(store, &interaction, submission_id.as_deref().map(|id| (queue_key.as_str(), id)))
                .map_err(|e| ("ui_interaction_rejected", e))?;
            let mut out = json!({
                "snapshot": committed.snapshot, "submission_text": committed.submission_text,
                "queued_submission_id": committed.action_id.as_ref().and(submission_id),
                "action_id": committed.action_id, "summary": committed.summary, "data_model": committed.data_model
            });
            if let Some(ref client_dm) = committed.a2ui_client_data_model { out["a2uiClientDataModel"] = client_dm.clone(); }
            Ok(out)
        },
        "module_list" => {
            let kind = args.str_or(&["kind"], "goal");
            Ok(json!({"kind": kind, "items": daemon_list_records::<Value>(suite, kind)?}))
        },
        "module_upsert" => {
            let kind = args.req_str(&["kind"], "invalid_argument", "missing 'kind'")?;
            let record = args.get("record").ok_or(("invalid_argument", "missing 'record'".into()))?;
            let id = record.str_any(&["id"]).map(ToString::to_string).unwrap_or_else(new_id);
            if kind == "automation" {
                use crate::automation_definition::{apply, Change};
                apply(store, Some(&id), args.val_any(&["expected_revision", "expectedRevision"]), Change::Replace(record))?;
            } else { daemon_upsert_record(suite, kind, &id, record)?; }
            Ok(json!({"ok": true, "id": id}))
        },
        "module_delete" => {
            let kind = args.req_str(&["kind"], "invalid_argument", "missing 'kind'")?;
            let id = args.req_str(&["id"], "invalid_argument", "missing 'id'")?;
            let deleted = if kind == "automation" {
                use crate::automation_definition::{apply, Change};
                apply(store, Some(id), args.val_any(&["expected_revision", "expectedRevision"]), Change::Delete)?
            } else { json!(daemon_delete_record(suite, kind, id)?) };
            Ok(json!({"deleted": deleted}))
        },
        "memory_search" => {
            let items: Vec<_> = nola_modules::memory::public_recall(
                store, args.str_or(&["query"], ""), args.str_any(&["namespace"]), args.u64_any(&["limit"]).unwrap_or(50) as usize,
            ).storage_err()?.into_iter().map(|r| r.item).collect();
            Ok(json!({"items": items}))
        },
        "memory_save" => Ok(json!(crate::memory_control::edit(store, "save", args, args, None)?.0)),
        "memory_delete" => {
            let id = args.req_str(&["id"], "invalid_argument", "missing 'id'")?;
            crate::memory_control::delete(store, id, &[args])?;
            Ok(json!({"deleted": id, "ok": true}))
        },
        "automation" | "model" | "skill" | "memory" | "mcp" | "data_source" => dispatch_domain_command(store, suite, cmd_type, args),
        "observe_automation_execution" => {
            let occ_id = args.req_str(&["occurrence_id", "run_id", "execution_id", "id"], "invalid_argument", "missing 'occurrence_id'")?;
            let run_rec = suite.get_record::<Value>("automation_run", occ_id).storage_err()?;
            let obs_state = store.kv_opt(&format!("automation_exec_state:{occ_id}")).unwrap_or_else(|| json!({}));
            let latest_worker = obs_state.get("latest_worker_observation").cloned().filter(|v| !v.is_null());
            let binding = obs_state.get("binding").cloned().filter(|v| !v.is_null());
            let receipt = obs_state.get("receipt").cloned().filter(|v| !v.is_null());
            let terminal = obs_state.get("terminal").cloned().filter(|v| !v.is_null());
            let run_status = run_rec.as_ref().and_then(|r| r.str_any(&["status"])).map(ToString::to_string);
            let worker_kind = latest_worker.as_ref().and_then(|w| w.str_any(&["kind"]));
            let phase = if terminal.is_some() || matches!(run_status.as_deref(), Some("completed" | "succeeded" | "failed" | "cancelled")) {
                "terminal"
            } else if run_status.as_deref() == Some("launch_failed") || worker_kind == Some("launch_failed") {
                "launch_failed"
            } else if binding.is_some() {
                "admitted"
            } else if let Some(kind) = worker_kind {
                match kind {
                    "preparing" => "preparing",
                    "admission_requested" | "exited" | "disconnected" => "admission_pending",
                    "launch_failed" => "launch_failed",
                    _ => "claimed",
                }
            } else if run_status.as_deref() == Some("running") { "claimed" } else { "queued" };
            let identity = obs_state.get("identity").cloned().filter(Value::is_object).unwrap_or_else(|| json!({
                "conversation_id": format!("automation:{occ_id}:conversation"),
                "submission_id": format!("automation:{occ_id}:submission"),
                "user_message_id": format!("automation:{occ_id}:user"),
                "assistant_message_id": format!("automation:{occ_id}:assistant"),
            }));
            Ok(json!({
                "phase": phase, "latest_worker_observation": latest_worker, "identity": identity,
                "binding": binding, "run_status": run_status, "terminal": terminal, "receipt": receipt,
                "notification_delivered": obs_state.bool_any(&["notification_delivered"]).unwrap_or(false),
            }))
        },
        "list_pending_automation_executions" => {
            let ids = store.pending_automation_ids(args.str_any(&["after_occurrence_id"]), args.u64_any(&["limit"]).unwrap_or(200)).storage_err()?;
            Ok(json!({"executions": ids, "occurrences": ids, "items": ids}))
        },
        "reconcile_automation_execution" => {
            let input = args.get("input").unwrap_or(args);
            let occ_id = pick_str(&[input, args], &["occurrence_id", "run_id", "execution_id", "id"])
                .ok_or(("invalid_argument", "missing 'occurrence_id'".into()))?;
            let reconciled_at = pick_i64(&[input, args], &["reconciled_at_ms"]).unwrap_or_else(now_ms);
            let key = format!("automation_exec_state:{occ_id}");
            store.with_write_tx(|tx| {
                let Some(mut state) = tx.get_kv(&key)? else { return Ok(Value::Null) };
                if !state["receipt"].is_null() { return Ok(state["receipt"].take()); }
                if !state["binding"].is_object() || !state["terminal"].is_object() { return Ok(Value::Null); }
                let Some(mut run) = tx.get_module_record::<Value>("automation_run", occ_id)? else { return Ok(Value::Null); };
                let terminal = &state["terminal"];
                let result = &terminal["result"];
                if state["binding"]["occurrence_id"] != occ_id || state["binding"]["run_id"] != result["run_id"]
                    || state["binding"]["conversation_id"] != result["conversation_id"]
                { return Ok(Value::Null); }
                run["status"] = json!(match result["value"]["kind"].as_str() {
                    Some("cancelled") => "cancelled",
                    Some("failed" | "blocked" | "incomplete") => "failed",
                    Some("answered" | "delegation_accepted" | "action_completed") => "completed",
                    _ => return Ok(Value::Null),
                });
                run["finished_at_ms"] = terminal["completed_at_ms"].clone();
                run["updated_at_ms"] = json!(reconciled_at);
                run["lease_token"] = Value::Null;
                run["lease_until_ms"] = Value::Null;
                tx.put_module_record("automation_run", occ_id, &run)?;
                let receipt = json!({
                    "binding": state["binding"], "terminal": state["terminal"], "reconciled_at_ms": reconciled_at,
                    "notification_id": format!("notif:{occ_id}")
                });
                state["receipt"] = receipt.clone();
                tx.set_kv(&key, &state)?;
                Ok(receipt)
            }).storage_err()
        },
        "observe_automation_worker" => {
            let input = args.get("input").unwrap_or(args);
            let Some(lease) = input.get("lease").or_else(|| args.get("lease")) else {
                let runs: Vec<Value> = suite.list_records("automation_run").unwrap_or_default();
                let pending_count = runs.iter().filter(|r| {
                        matches!(r.str_any(&["status"]), Some("queued" | "pending"))
                    }).count();
                let running_count = runs.iter().filter(|r| r.str_any(&["status"]) == Some("running")).count();
                return Ok(json!({
                    "status": if running_count > 0 { "active" } else { "idle" }, "pending_count": pending_count,
                    "running_count": running_count, "observed_at_ms": now_ms()
                }));
            };
            let occ_id = lease.req_str(&["occurrence_id"], "invalid_argument", "missing 'lease.occurrence_id'")?;
            let worker_id = lease.str_any(&["worker_id"]);
            let lease_token = lease.str_any(&["lease_token"]);
            let observation = input.get("observation").or_else(|| args.get("observation")).cloned()
                .ok_or(("invalid_argument", "missing 'observation'".into()))?;
            let observed_at_ms = pick_i64(&[input, args], &["observed_at_ms"]).unwrap_or_else(now_ms);
            store.with_write_tx(|tx| {
                let Some(mut run) = tx.get_module_record::<Value>("automation_run", occ_id)? else { return Ok(json!(false)); };
                if worker_id.is_none() || lease_token.is_none() || run.str_any(&["worker_id"]) != worker_id
                    || run.str_any(&["lease_token"]) != lease_token { return Ok(json!(false)); }
                let key = format!("automation_exec_state:{occ_id}");
                let mut state = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
                let kind = observation.str_or(&["kind"], "");
                state["latest_worker_observation"] = observation.clone();
                state["observed_at_ms"] = json!(observed_at_ms);
                if matches!(kind, "exited" | "disconnected" | "admission_requested" | "launch_failed") { state["uncertain"] = json!(true); }
                if kind == "launch_failed" {
                    if !state["binding"].is_null() { return Ok(json!(false)); }
                    run["status"] = json!("launch_failed");
                    run["error_json"] = json!(observation.to_string());
                    run["finished_at_ms"] = json!(observed_at_ms);
                    run["lease_token"] = Value::Null;
                    run["lease_until_ms"] = Value::Null;
                }
                run["updated_at_ms"] = json!(observed_at_ms);
                tx.set_kv(&key, &state)?;
                tx.put_module_record("automation_run", occ_id, &run)?;
                Ok(json!(true))
            }).storage_err()
        },
        "ack_automation_notification" => {
            let input = args.get("input").unwrap_or(args);
            let occ_id = pick_str(&[input, args], &["occurrence_id"]);
            let id = pick_str(&[input, args], &["notification_id", "id"]).unwrap_or("default");
            let ts = pick_i64(&[input, args], &["delivered_at_ms"]).unwrap_or_else(now_ms);
            if let Some(oid) = occ_id {
                let key = format!("automation_exec_state:{oid}");
                return store.with_write_tx(|tx| {
                    let Some(mut state) = tx.get_kv(&key)? else { return Ok(json!(false)) };
                    if state["receipt"]["notification_id"].as_str() != Some(id) { return Ok(json!(false)); }
                    state["notification_delivered"] = json!(true);
                    state["notification_id"] = json!(id);
                    state["notification_delivered_at_ms"] = json!(ts);
                    tx.set_kv(&key, &state)?;
                    Ok(json!(true))
                }).storage_err();
            }
            store.set_kv(&format!("automation_notif_ack:{id}"), &json!({"id": id, "acknowledged_at_ms": ts})).storage_err()?;
            Ok(json!({"ok": true, "acknowledged": true, "id": id, "acknowledged_at_ms": ts}))
        },
        "query_automation_occurrences" => {
            let input = args.get("input").unwrap_or(args);
            let def_id = pick_str(&[input, args], &["automation_id", "definition_id"]);
            let after_ms = pick_i64(&[input, args], &["after_ms"]);
            let through_ms = pick_i64(&[input, args], &["through_ms"]);
            let limit = pick_u64(&[input, args], &["limit"]).unwrap_or(100).clamp(1, 500) as usize;
            let mut occurrences: Vec<Value> = suite.list_records::<Value>("automation_run").storage_err()?.into_iter().filter(|r| {
                    def_id.is_none_or(|did| {
                        r.str_any(&["automation_id", "definition_id"])
                            == Some(did)
                    })
                }).filter(|r| {
                    let sched = r.i64_any(&["scheduled_for_ms"]);
                    after_ms.is_none_or(|a| sched.is_some_and(|s| s > a)) && through_ms.is_none_or(|t| sched.is_some_and(|s| s <= t))
                }).collect();

            let frequency = pick_str_non_empty(&[input, args], &["frequency"]);
            let once_at_ms = pick_i64(&[input, args], &["once_at_ms"]);

            if frequency.is_some() || once_at_ms.is_some() {
                let computed = compute_scheduled_automation_occurrences(def_id, input, after_ms, through_ms, limit);
                let mut seen_ts: HashSet<i64> = occurrences.iter().filter_map(|r| r.i64_any(&["scheduled_for_ms"])).collect();
                for occ in computed {
                    let ts = occ.i64_any(&["scheduled_for_ms"]);
                    if ts.is_none_or(|t| seen_ts.insert(t)) { occurrences.push(occ); }
                }
            }

            occurrences.sort_by_key(|r| { r.i64_any(&["scheduled_for_ms"]).unwrap_or(i64::MAX) });
            occurrences.truncate(limit);
            Ok(json!({"occurrences": occurrences, "items": occurrences}))
        },
        "inspect_mobile_permission_request" => {
            let input = args.get("input").unwrap_or(args);
            let request = input.get("request").or_else(|| args.get("request")).ok_or(("invalid_argument", "missing 'request'".into()))?;
            let payload = request.get("payload").cloned().ok_or(("invalid_argument", "missing 'request.payload'".into()))?;
            let perm_req_id = payload.req_str(&["permission_request_id", "request_id"], "invalid_argument", "missing 'permission_request_id'")?;
            let req_session_id = request.str_or(&["session_id"], "");
            let req_effect_id = request.get("effect_id").cloned().unwrap_or(Value::Null);
            let req_effect_str = req_effect_id.as_str().unwrap_or("");
            let cap_id = payload.str_or(&["capability_id"], "");
            let indexed_run_id = store.kv_str(&format!("perm_request_run:{perm_req_id}"))
                .or_else(|| (!req_effect_str.is_empty()).then(|| store.kv_str(&format!("effect_run:{req_effect_str}"))).flatten()).or_else(|| {
                    (!req_session_id.is_empty()).then(|| store.kv_opt(&format!("active_run:{req_session_id}"))).flatten()
                        .and_then(|v| v.str_any(&["run_id"]).map(str::to_owned))
                });
            let run = indexed_run_id.and_then(|rid| store.kv_opt(&format!("committed_run:{rid}")))
                .ok_or(("not_found", format!("permission request '{perm_req_id}' not found in active runs")))?;
            let pending = run["pending_permissions"].as_array().is_some_and(|items| {
                items.iter().any(|p| p["permission_request_id"] == perm_req_id && p["host_request_id"] == request["request_id"])
            });
            let matches_request = run["requests"].as_array().is_some_and(|items| {
                items.iter().any(|r| {
                    ["request_id", "effect_id", "session_id", "turn_id", "host_id", "payload"].iter().all(|key| r[*key] == request[*key])
                })
            });
            if !pending || !matches_request { return Err(("conflict", "permission request no longer matches the pending effect".into())); }
            let conv_id = run.str_any(&["conversation_id"]).unwrap_or(req_session_id);
            let run_id = run.str_or(&["run_id"], "");
            let core_session_id = if !req_session_id.is_empty() {
                req_session_id
            } else { run.str_any(&["session_id"]).unwrap_or(conv_id) };
            let capability = run.pointer("/core_config/host_catalog/capabilities").and_then(|c| c.get(cap_id)).cloned()
                .unwrap_or_else(|| json!({"id": cap_id, "title": cap_id}));
            let permission_domain = capability.pointer("/input_normalization/permission_contract/domain")
                .or_else(|| capability.get("permission_domain")).cloned().unwrap_or(Value::Null);
            let display_title = capability.str_any(&["title"]).filter(|s| !s.is_empty()).unwrap_or(cap_id);
            Ok(json!({
                "conversation_id": conv_id, "run_id": run_id, "core_session_id": core_session_id, "effect_id": req_effect_id,
                "request_id": perm_req_id, "payload": payload, "capability": capability, "permission_domain": permission_domain,
                "display_title": display_title
            }))
        },
        "load_conversation_metadata" => {
            let id = args.req_str(&["conversation_id", "id"], "invalid_argument", "missing conversation_id")?;
            let Some(sess) = get_session_case_insensitive(store, id).storage_err()? else { return Ok(Value::Null); };
            let eff_id = sess.id.as_str();
            let meta = store.get_kv(&format!("conv_metadata:{eff_id}")).ok().flatten().unwrap_or_else(|| json!({}));
            let sess_meta = store.get_kv(&crate::web_api::session_meta_key(eff_id)).ok().flatten().unwrap_or_else(|| json!({}));
            let rev = crate::web_api::session_revision(&sess_meta);
            let config_rev = sess_meta.i64_any(&["configurationRevision", "configuration_revision"]).unwrap_or(1).max(1);
            let conv = crate::web_api::session_to_conversation_json(store, &sess);
            let mut settings_json = context::settings_with_header(store, eff_id, &conv);
            if let Some(pin) = sess_meta.bool_any(&["isPinned"]) {
                if let Ok(Value::Object(mut fields)) = serde_json::from_str(settings_json.as_deref().unwrap_or("{}")) {
                    fields.insert("isPinned".into(), json!(pin));
                    settings_json = Some(Value::Object(fields).to_string());
                }
            }
            Ok(json!({
                "id": eff_id, "conversation_id": eff_id, "metadata": meta, "conversation": conv, "revision": rev,
                "configuration_revision": config_rev, "settings_json": settings_json
            }))
        },
        "patch_conversation_metadata" => {
            let input = args.get("input").unwrap_or(args);
            let id = pick_str(&[input, args], &["conversation_id", "id"]).ok_or(("invalid_argument", "missing conversation_id".into()))?;
            let mut sess = get_session_case_insensitive(store, id).storage_err()?.ok_or(("not_found", format!("conversation '{id}' not found")))?;
            let eff_id = sess.id.clone();
            let mut meta = store.get_kv(&format!("conv_metadata:{eff_id}")).ok().flatten().unwrap_or_else(|| json!({}));
            let patch_src = input.get("metadata").or_else(|| input.get("patch")).or_else(|| input.get("patch_json")).unwrap_or(input);
            let patch_obj = if let Some(s) = patch_src.as_str() {
                serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({}))
            } else { patch_src.clone() };
            if let (Some(dst), Some(src)) = (meta.as_object_mut(), patch_obj.as_object()) {
                for (k, v) in src { if !matches!(k.as_str(), "type" | "conversation_id" | "input") { dst.insert(k.clone(), v.clone()); } }
            }
            if let Some(title) = patch_obj.get("title").or_else(|| input.get("title")).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty())
            { sess.title = title.to_string(); }
            let sess_meta_key = crate::web_api::session_meta_key(&eff_id);
            let mut smeta = store.get_kv(&sess_meta_key).ok().flatten().unwrap_or_else(
                || json!({"isPinned": false, "revision": 1, "configurationRevision": 1}),
            );
            let flag = |names: &[&str]| patch_obj.bool_any(names).or_else(|| input.bool_any(names));
            ConversationShelf::write(&mut smeta, flag(&["is_pinned", "isPinned"]), flag(&["is_archived", "isArchived"]), now_ms());
            let next_rev = smeta.i64_any(&["revision"]).unwrap_or(1) + 1;
            smeta["revision"] = json!(next_rev);
            let _ = store.set_kv(&sess_meta_key, &smeta);
            store.set_kv(&format!("conv_metadata:{eff_id}"), &meta).storage_err()?;
            sess.updated_at_ms = now_ms();
            store.upsert_session(&sess).storage_err()?;
            let conv = crate::web_api::session_to_conversation_json(store, &sess);
            Ok(json!({
                "status": "committed", "conversation_id": eff_id, "metadata": meta, "snapshot": conv, "conversation": conv,
                "revision": next_rev, "ok": true
            }))
        },
        "search_conversation_text" => {
            let conv_id = args.str_any(&["conversation_id", "id"]);
            let query = args.str_or(&["query", "q"], "").trim();
            let q_lower = query.to_lowercase();
            let limit = args.u64_any(&["limit"]).unwrap_or(50).clamp(1, 200) as usize;
            let targets: Vec<String> = if let Some(cid) = conv_id {
                vec![cid.to_string()]
            } else { store.list_root_sessions(50).unwrap_or_default().into_iter().map(|s| s.id).collect() };
            let mut matches = Vec::new();
            for cid in targets {
                let (msgs, _) = crate::web_api::reconstruct_v2_messages(store, &cid);
                for (ordinal, m) in msgs.into_iter().enumerate() {
                    let content = m.str_or(&["content"], "");
                    let match_char_idx = if q_lower.is_empty() {
                        Some(0usize)
                    } else {
                        let lower = content.to_lowercase();
                        lower.find(&q_lower).map(|byte_idx| lower[..byte_idx].chars().count())
                    };
                    if let Some(start_char) = match_char_idx {
                        let msg_id = m.str_any(&["id"]).map(ToString::to_string).unwrap_or_else(|| format!("msg-{ordinal}"));
                        let part_id = format!("{msg_id}:text:0");
                        let snippet_start = start_char.saturating_sub(40);
                        let snippet: String = content.chars().skip(snippet_start).take(240).collect();
                        matches.push(json!({
                            "conversation_id": cid,
                            "message_id": msg_id,
                            "part_id": part_id,
                            "message_ordinal": ordinal as i64,
                            "seq": m.get("seq").cloned().unwrap_or(json!(ordinal)),
                            "role": m.get("role").cloned().unwrap_or(json!("assistant")),
                            "snippet": snippet,
                            "start_character": start_char as i64
                        }));
                        if matches.len() >= limit { break; }
                    }
                }
                if matches.len() >= limit { break; }
            }
            Ok(Value::Array(matches))
        },
        "prepare_goal_control_intent" => {
            let input = args.get("input").unwrap_or(args);
            let goal_id = pick_str(&[input, args], &["goal_id", "id"]).unwrap_or("");
            let conv_id = pick_str(&[input, args], &["conversation_id"]);
            let action = pick_str(&[input, args], &["action", "intent"]).unwrap_or("advance");
            let intent_id = new_id();
            let mut prepared = json!({
                "ok":true, "intent_id":intent_id, "goal_id":goal_id, "conversation_id":conv_id,
                "action":action, "ready":true
            });
            if let Some(operation) = input.str_non_empty(&["operation_id","operationId"]) {
                let owner = conv_id.filter(|id| !id.trim().is_empty()).ok_or(("invalid_argument","missing conversation_id".into()))?;
                if operation.len() > 256 || operation.chars().any(char::is_control) || !matches!(action,"start"|"pause"|"resume"|"cancel"|"schedule") {
                    return Err(("invalid_argument","invalid_goal_control".into()));
                }
                // Freeze the semantic command only. Credentials and invocation
                // configuration never belong to a durable control receipt.
                prepared["operation_id"] = json!(operation);
                prepared["control"] = json!({
                    "operationId":operation, "conversation_id":owner, "action":action,
                    "objective": input["objective"], "constraints":input["constraints"],
                    "expectedGoalId":input.val_any(&["expected_goal_id","expectedGoalId"]),
                    "expectedControlToken":input.val_any(&["expected_control_token","expectedControlToken"]),
                    "wakeAtEpochMs":input.val_any(&["wake_at_epoch_ms","wakeAtEpochMs"])
                });
            } else {
                let mut record = prepared.clone();
                record["prepared_at_ms"] = json!(now_ms());
                store.set_kv(&format!("goal_intent:{intent_id}"), &record).storage_err()?;
            }
            Ok(prepared)
        },
        "prepare_goal_execution" => {
            let input = args.get("input").unwrap_or(args);
            let goal_id = pick_str(&[input, args], &["goal_id", "goalID", "id"]).unwrap_or("");
            let conv_id = pick_str(&[input, args], &["conversation_id", "conversationID"]).unwrap_or("");
            let exec_id = input.str_non_empty(&["run_id", "execution_id"]).map(str::to_owned).unwrap_or_else(new_id);
            let contract_id = format!("goal-contract:{goal_id}:{exec_id}");
            let control_token = format!("goal-ctrl:{goal_id}");
            let assistant_message_id = format!("{exec_id}:assistant");
            let host_id = store.kv_str("host_id").unwrap_or_else(|| "local-host".into());
            let ts = now_ms();
            let cfg = crate::config::load_active_config(store);
            let primary_route = match crate::config::resolve_model_route(&cfg) {
                Ok(r) => json!({
                    "kind": "native", "connection_id": r.connection_id, "model_id": r.model,
                    "endpoint": r.endpoint, "protocol": r.protocol.as_str(), "context_window": r.context_window
                }),
                Err(_) => json!({
                    "kind": "native", "connection_id": "default", "model_id": "default", "endpoint": "", "protocol": "chat_completions",
                    "context_window": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS
                }),
            };
            let owner = json!({
                "execution_id": exec_id, "run_id": exec_id, "goal_id": goal_id, "conversation_id": conv_id, "contract_id": contract_id,
                "assistant_message_id": assistant_message_id, "control_token": control_token, "host_id": host_id, "prepared_at_ms": ts
            });
            let canonical = resolve_canonical_session_id(store, conv_id);
            let prepared = store.with_write_tx(|tx| {
                // A route lookup cannot claim a foreground execution. Only
                // begin_device_execution may write that goal's owner receipt.
                let view = tx.snapshot();
                if let Some((bound, _)) = view.goal_binding(goal_id)? {
                    return Ok(bound == canonical);
                }
                if tx.get_kv(&format!("conv_goal:{canonical}"))?.is_some() { return Ok(false); }
                if !goal_id.is_empty() {
                    tx.set_kv(&format!("goal_exec_owner:{goal_id}"), &owner)?;
                    if !conv_id.is_empty() {
                        let key = format!("goal_exec_owner_run:{canonical}:{goal_id}:{exec_id}");
                        if tx.get_kv(&key)?.is_some() { return Err(nola_store::StoreError::Other("goal_revision_conflict".into())); }
                        tx.set_kv(&key, &owner)?;
                        tx.set_kv(&format!("goal_for_conv:{canonical}"), &json!(goal_id))?;
                    }
                }
                if !conv_id.is_empty() { tx.set_kv(&format!("goal_exec_owner_conv:{canonical}"), &owner)?; }
                Ok(true)
            }).storage_err()?;
            if !prepared { return Err(("conflict","goal_ownership_mismatch".into())); }
            Ok(json!({
                "ok": true, "execution_id": exec_id, "goal_id": goal_id, "conversation_id": conv_id,
                "owner": owner, "ready": true,
                "identity": {
                    "conversation_id": conv_id, "goal_id": goal_id, "run_id": exec_id,
                    "contract_id": contract_id, "assistant_message_id": assistant_message_id,
                    "control_token": control_token
                },
                "template": {
                    "core_config": {
                        "turn_identity": {
                            "conversation_id": conv_id, "goal_id": goal_id, "run_id": exec_id,
                            "assistant_message_id": assistant_message_id,
                            "host_invocation": {"primary": primary_route}
                        }
                    }
                }
            }))
        },
        "load_goal_execution_owner" => {
            let goal_id = args.str_non_empty(&["goal_id", "goalID", "id"]);
            let conv_id = args.str_non_empty(&["conversation_id", "conversationID"]);
            let run_id = args.str_non_empty(&["run_id", "runID"]);
            let canonical = conv_id.map(|owner| resolve_canonical_session_id(store, owner));
            let owner = match (canonical.as_deref(), goal_id, run_id) {
                (Some(cid), Some(gid), Some(rid)) => store.get_kv(&format!("goal_exec_owner_run:{cid}:{gid}:{rid}")),
                (_, Some(gid), _) => store.get_kv(&format!("goal_exec_owner:{gid}")),
                (Some(cid), _, _) => store.get_kv(&format!("goal_exec_owner_conv:{cid}")),
                _ => return Ok(Value::Null),
            }.storage_err()?;
            let Some(mut owner) = owner.filter(Value::is_object) else { return Ok(Value::Null); };
            if goal_id.is_some_and(|id| owner["goal_id"] != id)
                || canonical.as_ref().is_some_and(|id| owner["conversation_id"] != id.as_str())
                || run_id.is_some_and(|id| owner["run_id"] != id)
            {
                return Ok(Value::Null);
            }
            owner["owner"] = owner.clone();
            Ok(owner)
        },
        "effective_permission_grants" => {
            let conv_id = args.str_any(&["conversation_id", "id"]);
            let (profile, rev) = read_permission_state(store, conv_id);
            let grants = load_durable_permission_grants(store, conv_id);
            let rules: Vec<Value> = grants.iter().filter_map(|g| Some(json!({
                "capability_pattern": g.str_any(&["capability_pattern", "capability", "tool"])?,
                "resource_pattern": g.str_or(&["resource_pattern", "resource"], "*"),
                "decision": g.str_or(&["decision", "action"], "allow"), "source": g.str_or(&["source"], "grant")
            }))).collect();
            Ok(json!({"conversation_id": conv_id, "permission_profile": profile, "grants": grants, "rules": rules, "revision": rev}))
        },
        "canonical_run_terminal" => {
            let conv = args.str_or(&["conversation_id"], "");
            let run = args.req_str_non_empty(&["run_id","id"], "invalid_argument", "missing run_id")?;
            store.with_read_snapshot(|view| {
                if let Some(receipt) = view.get_kv(&format!("run_terminal:{run}"))?
                    .filter(|r| r["run_id"] == run && (conv.is_empty() || r["conversation_id"] == conv))
                {
                    return Ok(receipt);
                }
                if conv.is_empty() { return Ok(Value::Null); }
                Ok(view.get_kv(&format!("run_terminal_seal:{conv}:{run}"))?
                    .filter(|seal| seal["identity"]["conversation_id"] == conv && seal["identity"]["run_id"] == run)
                    .map(|seal| json!({
                        "conversation_id":conv, "run_id":run, "assistant_message_id":seal["identity"]["assistant_message_id"],
                        "status":"sealed", "result":seal["result"], "result_digest":seal["result_digest"],
                        "completed_at_ms":seal["completed_at_ms"]
                    })).unwrap_or(Value::Null))
            }).storage_err()
        },
        "inspect_unknown_effect_recovery" => {
            let conv_id = args.str_or(&["conversation_id", "id"], "");
            if let (Some(run), Some(assistant)) = (args["expected_run_id"].as_str(), args["assistant_message_id"].as_str()) {
                if let Some(inspection) = run_journal::interrupted_model_inspection(store, conv_id, run)? {
                    return Ok(if inspection["assistant_message_id"] == assistant { inspection } else { Value::Null });
                }
            }
            let mut items = store.kv_arr(&format!("unknown_effect_recovery:{conv_id}"));
            let verification = store.kv_opt(&format!("turn_verification:{conv_id}"));
            if let Some(files) = verification.as_ref().and_then(|v| v.arr_any(&["modified_files"])) {
                for f in files.iter().filter(|f| f.bool_any(&["verified_after_edit"]) == Some(false)) {
                    items.push(json!({"kind": "unverified_file_modification", "uri": f["uri"], "operation": f["operation"], "last_modified_step": f["last_modified_step"]}));
                }
            }
            if items.is_empty() && (args.get("expected_run_id").is_some() || args.get("assistant_message_id").is_some()) {
                return Ok(Value::Null);
            }
            Ok(json!({"conversation_id": conv_id, "pending": !items.is_empty(), "items": items, "turn_verification": verification.unwrap_or(Value::Null)}))
        },
        "resolve_unknown_effect_recovery" | "resolve_owned_task_recovery" => {
            let input = args.get("input").unwrap_or(args);
            if cmd_type == "resolve_unknown_effect_recovery" && input["run_id"].is_string() && input["targets"].is_array() {
                return run_journal::preserve_unknown_model_outcome(store, input);
            }
            let conv_id = pick_str(&[input, args], &["conversation_id", "id"]).unwrap_or("");
            let prefix = if cmd_type == "resolve_unknown_effect_recovery" { "unknown_effect_recovery" } else { "owned_task_recovery" };
            let _ = store.set_kv(&format!("{prefix}:{conv_id}"), &json!([]));
            Ok(json!({"ok": true, "conversation_id": conv_id, "resolved": true}))
        },
        "inspect_owned_task_recovery" => {
            let conv_id = args.str_or(&["conversation_id", "id"], "");
            let mut tasks = store.kv_arr(&format!("owned_task_recovery:{conv_id}"));
            tasks.extend(durable_tasks(store, conv_id).storage_err()?.into_iter().filter(|t| {
                matches!(t.str_or(&["status"], ""), "running" | "interrupted")
            }));
            Ok(json!({"conversation_id": conv_id, "pending": !tasks.is_empty(), "tasks": tasks}))
        },
        "read_historical_part" => {
            let conv_id = req_conv(args)?;
            let part_id = args.str_any(&["part_id", "message_id"]);
            let found_event = if let Some(seq) = args.i64_any(&["seq"]) {
                store.read_event_range(conv_id, seq, 1).storage_err()?.into_iter().find(|e| e.seq == seq)
            } else if let Some(q) = args.str_non_empty(&["query"]) {
                store.search_events_fts(Some(conv_id), q, 1).storage_err()?.into_iter().next()
            } else if let Some(pid) = part_id {
                let matches_pid = |e: &nola_store::StoredEvent| {
                    e.payload.str_any(&["id"]) == Some(pid) || e.payload.str_any(&["message_id"]) == Some(pid) || e.payload.str_any(&["part_id"]) == Some(pid)
                };
                let mut hit = pid.strip_prefix("ev-").or_else(|| pid.strip_prefix("msg-"))
                    .and_then(|r| r.split(':').next()).and_then(|s| s.parse::<i64>().ok())
                    .and_then(|sq| store.read_event_range(conv_id, sq, 1).ok().and_then(|v| v.into_iter().find(|e| e.seq == sq)));
                if hit.is_none() { hit = store.search_events_fts(Some(conv_id), pid, 16).ok().and_then(|v| v.into_iter().find(matches_pid)); }
                if hit.is_none() {
                    let mut cursor = 1i64;
                    while hit.is_none() {
                        let batch = store.read_event_range(conv_id, cursor, 64).storage_err()?;
                        if batch.is_empty() { break; }
                        cursor = batch.last().map(|e| e.seq + 1).unwrap_or(cursor + 64);
                        hit = batch.into_iter().find(|e| format!("ev-{}", e.seq) == pid || format!("msg-{}", e.seq) == pid || matches_pid(e));
                    }
                }
                hit
            } else { None };
            Ok(match found_event {
                Some(ev) => {
                    let content = ev.payload.str_or(&["content", "text", "delta"], "").to_string();
                    let role = stored_event_role(&ev);
                    let resolved_id = ev.payload.str_any(&["id"]).map(str::to_owned).unwrap_or_else(|| format!("ev-{}", ev.seq));
                    json!({
                        "conversation_id": conv_id, "part_id": part_id.unwrap_or(&resolved_id),
                        "seq": ev.seq, "kind": ev.kind, "content": content, "found": true,
                        "message": {"id": resolved_id, "seq": ev.seq, "role": role, "content": content, "created_at_ms": ev.created_at_ms}
                    })
                }
                None => json!({"conversation_id": conv_id, "part_id": part_id, "content": "", "found": false}),
            })
        },
        "read_conversation_text_range" => {
            let conv_id = args.req_str(&["conversation_id", "id"], "invalid_argument", "missing conversation_id")?;
            let message_id = args.str_or(&["message_id"], "");
            let part_id = args.str_or(&["part_id"], "");
            let query = args.str_non_empty(&["query"]);
            let from_seq = args.i64_any(&["from_seq", "start_seq"]);
            let offset_bytes_arg = args.u64_any(&["offset_bytes"]);
            let limit_bytes_arg = args.u64_any(&["limit_bytes"]).map(|v| v as usize);
            let start_offset = args.u64_any(&["start_offset", "offset"]).unwrap_or(0) as usize;
            let max_chars = args.u64_any(&["max_chars", "length", "limit", "limit_bytes"]).unwrap_or(8192).clamp(1, 200_000) as usize;

            let format_ev = |ev: &nola_store::StoredEvent| -> Option<String> {
                let text = ev.payload.str_or(&["content", "text", "delta"], "");
                (!text.is_empty()).then(|| format!("[{}]\n{text}", stored_event_role(ev)))
            };

            if let Some(q) = query {
                let hits = store.search_events_fts(Some(conv_id), q, 64).storage_err()?;
                let matched_text = hits.iter().filter_map(format_ev).collect::<Vec<_>>().join("\n\n");
                let chars: Vec<char> = matched_text.chars().collect();
                let total = chars.len();
                let (slice, start, end, offset_bytes, has_more) = if let Some(req_offset_bytes) = offset_bytes_arg {
                    let max_bytes = limit_bytes_arg.unwrap_or(max_chars.saturating_mul(4));
                    let mut byte_pos: u64 = 0;
                    let mut start_idx = total;
                    let mut end_idx = total;
                    let mut out = String::new();
                    let mut more = false;
                    for (idx, ch) in chars.iter().enumerate() {
                        let ch_len = ch.len_utf8() as u64;
                        if byte_pos < req_offset_bytes {
                            byte_pos += ch_len;
                            continue;
                        }
                        if start_idx == total { start_idx = idx; }
                        if out.len() + ch.len_utf8() > max_bytes {
                            end_idx = idx;
                            more = true;
                            break;
                        }
                        out.push(*ch);
                        byte_pos += ch_len;
                        end_idx = idx + 1;
                    }
                    (out, start_idx, end_idx, req_offset_bytes, more)
                } else {
                    let start = start_offset.min(total);
                    let mut end = (start + max_chars).min(total);
                    let mut out = String::new();
                    let mut more = end < total;
                    for (idx, ch) in chars[start..end].iter().enumerate() {
                        if let Some(lim) = limit_bytes_arg {
                            if out.len() + ch.len_utf8() > lim {
                                end = start + idx;
                                more = true;
                                break;
                            }
                        }
                        out.push(*ch);
                    }
                    let prefix_bytes = chars[..start].iter().map(|c| c.len_utf8() as u64).sum::<u64>();
                    (out, start, end, prefix_bytes, more)
                };
                let next_offset_bytes = offset_bytes.saturating_add(slice.len() as u64);
                let total_utf8_bytes = if has_more {
                    (matched_text.len() as u64).max(next_offset_bytes.saturating_add(1))
                } else { next_offset_bytes };
                return Ok(json!({
                    "conversation_id": conv_id, "message_id": message_id, "part_id": part_id, "text": slice, "start_offset": start,
                    "end_offset": end, "total_chars": total, "has_more": has_more, "match_count": hits.len(),
                    "offset_bytes": offset_bytes, "next_offset_bytes": next_offset_bytes, "total_utf8_bytes": total_utf8_bytes,
                    "end_of_content": !has_more
                }));
            }

            // Stream bounded slices via `Store::read_event_range` without materializing full transcript!
            let mut cursor_seq = from_seq.unwrap_or(1).max(1);
            let mut collected = String::new();
            let mut seen_chars = 0usize;
            let mut seen_bytes: u64 = 0;
            let mut prefix_bytes: u64 = 0;
            let mut slice_out = String::new();
            let mut has_more = false;
            let target_end = start_offset.saturating_add(max_chars);
            let max_bytes = limit_bytes_arg.unwrap_or(usize::MAX);

            'outer: loop {
                let batch = store.read_event_range(conv_id, cursor_seq, 64).storage_err()?;
                if batch.is_empty() { break; }
                let batch_len = batch.len();
                cursor_seq = batch.last().map(|e| e.seq + 1).unwrap_or(cursor_seq + 64);
                for ev in &batch {
                    let Some(block) = format_ev(ev) else { continue; };
                    let sep = if !collected.is_empty() {
                        collected.clear();
                        "\n\n"
                    } else { "" };
                    collected.push('x');
                    for ch in sep.chars().chain(block.chars()) {
                        let ch_bytes = ch.len_utf8();
                        if let Some(req_offset_bytes) = offset_bytes_arg {
                            if seen_bytes < req_offset_bytes {
                                seen_bytes += ch_bytes as u64;
                                seen_chars += 1;
                                continue;
                            }
                            if slice_out.len() + ch_bytes > max_bytes {
                                seen_bytes += ch_bytes as u64;
                                seen_chars += 1;
                                has_more = true;
                                break 'outer;
                            }
                            slice_out.push(ch);
                            seen_bytes += ch_bytes as u64;
                            seen_chars += 1;
                        } else {
                            if seen_chars < start_offset {
                                prefix_bytes += ch_bytes as u64;
                            } else if seen_chars < target_end {
                                if slice_out.len() + ch_bytes > max_bytes {
                                    seen_bytes += ch_bytes as u64;
                                    seen_chars += 1;
                                    has_more = true;
                                    break 'outer;
                                }
                                slice_out.push(ch);
                            }
                            seen_bytes += ch_bytes as u64;
                            seen_chars += 1;
                            if seen_chars > target_end {
                                has_more = true;
                                break 'outer;
                            }
                        }
                    }
                }
                if batch_len < 64 { break; }
            }
            let end_offset = start_offset + slice_out.chars().count();
            let offset_bytes = offset_bytes_arg.unwrap_or(prefix_bytes);
            let next_offset_bytes = offset_bytes.saturating_add(slice_out.len() as u64);
            let total_utf8_bytes = if has_more {
                seen_bytes.max(next_offset_bytes.saturating_add(1))
            } else { next_offset_bytes };
            Ok(json!({
                "conversation_id": conv_id, "message_id": message_id, "part_id": part_id, "text": slice_out,
                "start_offset": start_offset, "end_offset": end_offset, "total_chars": seen_chars, "has_more": has_more,
                "offset_bytes": offset_bytes, "next_offset_bytes": next_offset_bytes, "total_utf8_bytes": total_utf8_bytes,
                "end_of_content": !has_more
            }))
        },
        "load_conversation_task_projection_v1" => {
            let conv_id = req_conv(args)?;
            let canonical = resolve_canonical_session_id(store, conv_id);
            let committed = lookup_active_run(store, &canonical).and_then(|a| a.str_any(&["run_id"]).map(str::to_owned))
                .and_then(|rid| store.kv_opt(&format!("committed_run:{rid}")));
            let core_session_id = committed.as_ref().and_then(|r| r.str_any(&["session_id"])).unwrap_or(&canonical);
            let (projection, todos) = store.with_read_snapshot(|view| Ok((
                crate::runtime_state::task_projection_in_snapshot(view, conv_id, core_session_id, reader_locale(args))?,
                nola_engine::planning::session_todos_snapshot(view, &canonical)?.raw,
            ))).storage_err()?;
            Ok(json!({
                "conversation_id": conv_id, "core_session_id": core_session_id,
                "checkpoint_revision": committed.as_ref().and_then(|r| r.str_any(&["checkpoint_revision"])).unwrap_or("1"),
                "checkpoint_event_cursor": committed.as_ref().and_then(|r| r.str_any(&["checkpoint_event_cursor"])).unwrap_or("1"),
                "task_projection": projection,
                "todos": todos, "tasks": todos, "plan": load_session_plan(store, conv_id),
                "goals": suite.list_records::<GoalRecord>("goal").unwrap_or_default()
            }))
        },
        "context" => dispatch_context_command(store, args),
        "prepare_in_place_resend" => {
            let input = args.get("input").unwrap_or(args);
            let raw_conv_id = pick_str(&[input, args], &["conversation_id", "id"])
                .ok_or(("invalid_argument", "missing conversation_id".into()))?;
            let resolved_conv_id = get_session_case_insensitive(store, raw_conv_id).storage_err()?
                .map(|s| s.id).unwrap_or_else(|| raw_conv_id.to_string());
            let conv_id = resolved_conv_id.as_str();
            let op_id = input.str_non_empty(&["operation_id"]).map(ToString::to_string).unwrap_or_else(new_id);
            let op_key = format!("prepared_in_place_resend_op:{op_id}");
            if let Some(existing) = store.kv_opt(&op_key) { return Ok(existing); }
            let boundary = match (input.i64_any(&["from_seq", "truncate_from_seq", "target_seq"]), input.str_any(&["message_id"])) {
                (Some(seq), _) if seq > 0 => HistoryBoundary::Sequence(seq),
                (None, Some(id)) => HistoryBoundary::Message(id),
                _ => return Err(("invalid_argument", "missing or invalid edit point".into())),
            };
            let experts: Vec<Value> = input.arr_any(&["selected_experts"]).into_iter().flatten().enumerate().map(|(idx, e)| {
                let agent_id = e.str_non_empty(&["agent_id", "id"]).unwrap_or("expert").to_string();
                let participant_id = e.str_non_empty(&["participant_id", "id"]).map(ToString::to_string)
                    .unwrap_or_else(|| format!("participant-{agent_id}-{idx}"));
                let context_conversation_id = e.str_non_empty(&["context_conversation_id"]).map(ToString::to_string)
                    .unwrap_or_else(|| format!("{conv_id}:expert:{participant_id}"));
                json!({
                    "participant_id": participant_id, "agent_id": agent_id,
                    "agent_revision": e.i64_any(&["agent_revision"]).unwrap_or(1), "context_conversation_id": context_conversation_id
                })
            }).collect();
            let prepared = json!({
                "input": input, "run_id": op_id, "user_message_id": format!("{op_id}:user"),
                "experts": experts, "deferred_rewind": false
            });
            store.prepare_resend(conv_id, Some(boundary), &op_key, &format!("prepared_in_place_resend:{conv_id}"), prepared)
                .map_err(|e| if e.is_missing_row() { ("not_found", "edited message no longer exists".into()) } else { ("storage_error", e.to_string()) })
        },
        "prepare_edited_resend" => {
            let input = args.get("input").unwrap_or(args);
            let raw_source_conv_id = pick_str_non_empty(&[input, args], &["source_conversation_id", "conversation_id", "id"])
                .ok_or(("invalid_argument", "missing conversation_id".into()))?;
            let resolved_source_conv_id = get_session_case_insensitive(store, raw_source_conv_id).storage_err()?
                .map(|s| s.id).unwrap_or_else(|| raw_source_conv_id.to_string());
            let source_conv_id = resolved_source_conv_id.as_str();
            let target_conv_id = pick_str_non_empty(&[input, args], &["target_conversation_id"]).unwrap_or(source_conv_id);
            let op_id = input.str_non_empty(&["operation_id"]).map(ToString::to_string).unwrap_or_else(new_id);
            let source_msg_id = input.str_or(&["source_message_id", "message_id"], "").to_string();
            let edited_text = input.str_or(&["edited_text"], "");
            let canonical_input = json!({
                "operation_id": op_id, "source_conversation_id": source_conv_id, "source_message_id": source_msg_id,
                "expected_source_revision": input.i64_any(&["expected_source_revision"]).unwrap_or(1),
                "expected_source_message_revision": input.u64_any(&["expected_source_message_revision"]).unwrap_or(1),
                "edited_text": edited_text, "target_conversation_id": target_conv_id, "title": input.str_or(&["title"], "Edited conversation"),
                "created_at_ms": input.i64_any(&["created_at_ms"]).unwrap_or_else(now_ms)
            });
            let (profile_id, endpoint, model_name, proto_str) = match crate::config::resolve_model_route(&crate::config::load_active_config(store)) {
                Ok(r) => (format!("{}:{}", r.connection_id, r.model), r.endpoint, r.model, r.protocol.as_str().to_string()),
                Err(_) => ("default".into(), String::new(), "default".into(), "chat_completions".into()),
            };
            let source_run_id = format!("src-run-{source_conv_id}");
            let prepared = json!({
                "input": canonical_input,
                "source": {
                    "conversation_id": source_conv_id, "message_id": source_msg_id, "run_id": source_run_id,
                    "assistant_message_id": format!("{source_run_id}:assistant"),
                    "body_sha256": sha256_hex(edited_text.as_bytes()),
                    "invocation_config_sha256": sha256_hex(format!("{profile_id}:{endpoint}:{proto_str}").as_bytes()),
                    "model": {
                        "version": 1,
                        "primary": {"profile_id": profile_id, "endpoint": endpoint, "model_name": model_name, "protocol": proto_str},
                        "fallbacks": [], "generation": {}, "output_admission": {},
                        "model_capability": {
                            "profileId": profile_id, "revision": 1, "instructionProfile": "default",
                            "nativeToolCalls": true, "parallelToolCalls": true, "reasoning": false,
                            "reasoningContinuity": false, "promptCache": false, "visionInput": false,
                            "nativePdfInput": false, "contextWindowTokens": nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS,
                            "maxOutputTokens": 16384, "requestContinuation": false, "maxRequestContinuations": 0,
                            "streamText": true, "streamReasoning": false, "streamToolCalls": true, "directToolCapabilityIds": []
                        }
                    }
                },
                "user_message_id": format!("{op_id}:user"), "assistant_message_id": format!("{op_id}:assistant"),
                "run_id": op_id, "admitted_run_id": Value::Null
            });
            let boundary = match input.i64_any(&["from_seq", "truncate_from_seq", "target_seq"]) {
                Some(seq) => Some(HistoryBoundary::Sequence(seq)),
                None if !source_msg_id.is_empty() && target_conv_id.eq_ignore_ascii_case(source_conv_id) => Some(HistoryBoundary::Message(&source_msg_id)),
                None => None,
            };
            store.prepare_resend(source_conv_id, boundary, &format!("prepared_edited_resend_op:{op_id}"),
                &format!("prepared_edited_resend:{target_conv_id}"), prepared).storage_err()
        },
        "load_prepared_edited_resend" => Ok(store.get_kv(&format!("prepared_edited_resend:{}", req_conv(args)?)).storage_err()?.unwrap_or(Value::Null)),
        "load_prepared_in_place_resend" => {
            let op_id = args.str_non_empty(&["operation_id"]);
            let conv_id = args.str_non_empty(&["conversation_id", "id"]);
            if let Some(oid) = op_id {
                if let Some(found) = store.get_kv(&format!("prepared_in_place_resend_op:{oid}")).storage_err()? { return Ok(found); }
            }
            if let Some(cid) = conv_id {
                return Ok(store.get_kv(&format!("prepared_in_place_resend:{cid}")).storage_err()?.unwrap_or(Value::Null));
            }
            if op_id.is_some() { Ok(Value::Null) } else { Err(("invalid_argument", "missing conversation_id or operation_id".into())) }
        },
        "load_conversation_source_owner" | "prepare_remote_submission" | "bind_remote_submission_request"
        | "read_remote_submission_intent" | "read_remote_submission_request" | "accept_remote_submission_receipt"
        | "abandon_prepared_remote_submission" | "adopt_observed_remote_run" => remote_submission::dispatch(store,cmd_type,args),
        "inspect_run_recovery" => {
            let conv_id = args.str_or(&["conversation_id", "id"], "");
            let run_id = args.str_or(&["expected_run_id", "run_id"], "");
            let assistant_message_id = args.str_or(&["assistant_message_id"], "");
            let canonical = resolve_canonical_session_id(store, conv_id);
            let conv_id = canonical.as_str();
            let intent = remote_submission::pending_for_recovery(store, conv_id, run_id).storage_err()?;
            let active_run_val = foreground_run(store, conv_id)?;
            let exact_observation = if !run_id.is_empty() && !assistant_message_id.is_empty() {
                Some(host_run::inspect(store, conv_id, run_id, assistant_message_id, active_run_val.as_ref())?)
            } else { None };
            let verification = store.get_kv(&format!("turn_verification:{conv_id}")).ok().flatten();
            let has_unverified_edits = verification.as_ref().and_then(|v| v.bool_any(&["all_modified_verified"]))
                == Some(false);
            let durable_tasks: Vec<Value> = durable_tasks(store, conv_id).storage_err()?.into_iter()
                .filter(|t| run_id.is_empty() || t.str_any(&["task_id", "id"]) == Some(run_id)).collect();
            let has_interrupted_task = durable_tasks.iter().any(|t| {
                matches!(t.str_any(&["status"]), Some("interrupted" | "running" | "failed"))
            });
            let recoverable = has_interrupted_task || active_run_val.is_some() || !intent.is_null() || has_unverified_edits;
            let state = if has_interrupted_task {
                "interrupted"
            } else if active_run_val.is_some() {
                "active"
            } else if has_unverified_edits {
                "unverified"
            } else if !intent.is_null() {
                "pending_submission"
            } else { "idle" };
            Ok(json!({
                "conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_message_id, "recoverable": recoverable,
                "state": state, "observation": exact_observation.unwrap_or_else(|| json!({"state":state, "source_host_id":Value::Null})),
                "pending_intent": intent, "active_run": active_run_val.unwrap_or(Value::Null), "durable_tasks": durable_tasks,
                "turn_verification": verification.unwrap_or(Value::Null)
            }))
        },
        "accept_remote_run_context_usage" => {
            let input = args.get("input").unwrap_or(args);
            let source_host_id = pick_str(&[input, args], &["source_host_id"]).unwrap_or("remote");
            let record = input.get("record").or_else(|| args.get("record")).cloned().unwrap_or_else(|| json!({}));
            let conv_id = record.get("identity").and_then(|i| i.get("conversation_id")).or_else(|| input.get("conversation_id"))
                .and_then(|v| v.as_str()).unwrap_or("default");
            let run_id = record.get("identity").and_then(|i| i.get("run_id")).and_then(|v| v.as_str()).unwrap_or("default");
            store.set_kv(
                    &format!("remote_run_ctx_usage:{conv_id}:{run_id}"),
                    &json!({"source_host_id": source_host_id, "record": record, "accepted_at_ms": now_ms()}),
                ).storage_err()?;
            let mut resp = if record.is_object() {
                record
            } else { json!({}) };
            if let Some(obj) = resp.as_object_mut() {
                obj.insert("ok".into(), json!(true));
                obj.insert("accepted".into(), json!(true));
            }
            Ok(resp)
        },
        "pending_sync_changes" => {
            let scope = args.str_any(&["scope"]).filter(|s| !s.trim().is_empty());
            let limit = args.u64_any(&["limit"]).unwrap_or(100).clamp(1, 1000) as usize;
            let changes = store.list_pending_sync_changes(scope, limit).storage_err()?;
            let items: Vec<Value> = changes.into_iter().map(|c| {
                    let parsed_payload = serde_json::from_str::<Value>(&c.payload_json).ok();
                    let revision = parsed_payload.as_ref().and_then(|p| p.i64_any(&["revision"])).unwrap_or(1);
                    let deleted = parsed_payload.as_ref().and_then(|p| {
                            p.get("deleted").and_then(|v| v.as_bool()).or_else(|| p.get("deleted_at_ms").map(|v| !v.is_null()))
                        }).unwrap_or(false);
                    json!({
                        "id": c.id, "operation_id": c.id, "scope": c.scope, "entity_kind": c.entity_kind, "entity_type": c.entity_kind,
                        "entity_id": c.entity_id, "revision": revision, "deleted": deleted, "payload_json": c.payload_json,
                        "created_at_ms": c.created_at_ms, "resolved": c.resolved
                    })
                }).collect();
            Ok(Value::Array(items))
        },
        "resolve_sync_change" => {
            let input = args.get("input").unwrap_or(args);
            let mut resolved_any = false;
            if let Some(ids) = input.arr_any(&["ids", "operation_ids"]) {
                for id_val in ids {
                    if let Some(id) = id_val.as_str().filter(|s| !s.trim().is_empty()) {
                        if store.resolve_sync_change(id).storage_err()? { resolved_any = true; }
                    }
                }
            } else if let Some(id) = pick_str(&[input, args], &["id", "change_id", "operation_id"]).filter(|s| !s.trim().is_empty())
            { resolved_any = store.resolve_sync_change(id).storage_err()?; }
            Ok(json!(resolved_any))
        },
        "get_sync_cursor" => {
            let peer_id = args.str_any(&["peer_id", "replica_id", "replicaID", "scope", "source_host_id"])
                .filter(|s| !s.trim().is_empty()).unwrap_or("default");
            let cursor = store.get_sync_cursor(peer_id).storage_err()?;
            match cursor {
                Some(raw) => {
                    let parsed_cursor = raw.parse::<i64>().map(|n| json!(n)).unwrap_or_else(|_| json!(raw));
                    Ok(json!({
                        "peer_id": peer_id,
                        "replica_id": peer_id,
                        "cursor": parsed_cursor,
                        "cursor_str": raw,
                        "updated_at_ms": now_ms()
                    }))
                }
                None => Ok(Value::Null),
            }
        },
        "save_sync_cursor" => {
            let input = args.get("input").unwrap_or(args);
            let peer_id = pick_str_non_empty(&[input, args], &["peer_id", "replica_id", "replicaID", "scope"]).unwrap_or("default");
            let cursor_val = pick_val(&[input, args], &["cursor"]).cloned().unwrap_or_else(|| json!("0"));
            let cursor_str = match &cursor_val { Value::String(s) => s.clone(), other => other.to_string(), };
            store.save_sync_cursor(peer_id, &cursor_str).storage_err()?;
            Ok(json!({
                "ok": true, "peer_id": peer_id, "replica_id": peer_id, "cursor": cursor_val,
                "cursor_str": cursor_str, "updated_at_ms": input.i64_any(&["updated_at_ms", "updatedAtMs"]).unwrap_or_else(now_ms)
            }))
        },
        "apply_remote_sync_page" => {
            let input = args.get("input").unwrap_or(args);
            let peer_id = pick_str_non_empty(&[input, args], &["peer_id", "replica_id", "replicaID", "source_host_id"]).unwrap_or("remote");
            let next_cursor_val = pick_val(&[input, args], &["next_cursor", "nextCursor", "cursor"]).cloned();
            let items: Vec<Value> = pick_val(&[input, args], &["changes", "items", "records", "events"]).and_then(Value::as_array).cloned().unwrap_or_default();
            let (mut applied, mut skipped, ts) = (0usize, 0usize, now_ms());
            for item in items {
                let change_id = item.str_non_empty(&["id", "change_id"]).map(ToString::to_string).unwrap_or_else(|| sha256_hex(item.to_string().as_bytes()));
                let dedup_key = format!("sync_applied:{peer_id}:{change_id}");
                if store.kv_opt(&dedup_key).is_some() { skipped += 1; continue; }
                let scope = item.str_or(&["scope", "conversation_id"], "global");
                let entity_kind = item.str_or(&["entity_kind", "kind"], "module_record");
                let entity_id = item.str_non_empty(&["entity_id", "key"]).unwrap_or(&change_id);
                let payload: Value = item.get("payload").cloned()
                    .or_else(|| item.str_any(&["payload_json"]).map(|raw| serde_json::from_str(raw).unwrap_or_else(|_| json!({"raw": raw}))))
                    .unwrap_or_else(|| item.clone());
                let apply_res: Result<(), String> = match entity_kind {
                    "session" | "conversation" => store.upsert_session(&Session {
                        id: payload.str_any(&["id"]).unwrap_or(entity_id).to_string(),
                        title: payload.str_or(&["title"], "Synced conversation").to_string(),
                        workspace_root: payload.str_any(&["workspace_root"]).map(ToString::to_string).unwrap_or_else(|| suite.workspace_root.display().to_string()),
                        model_connection: payload.str_any(&["model_connection"]).map(ToString::to_string),
                        model_id: payload.str_any(&["model_id"]).map(ToString::to_string),
                        created_at_ms: payload.i64_any(&["created_at_ms"]).unwrap_or(ts),
                        updated_at_ms: payload.i64_any(&["updated_at_ms"]).unwrap_or(ts),
                    }).map_err(|e| e.to_string()),
                    "event" => {
                        let ev_kind = payload.get("kind").or_else(|| item.get("event_kind")).and_then(Value::as_str).unwrap_or("sync_event");
                        store.append_event(scope, ev_kind, payload.get("payload").cloned().unwrap_or_else(|| payload.clone()), 50_000).map(|_| ()).map_err(|e| e.to_string())
                    }
                    "memory" => store.upsert_memory(&MemoryItem {
                        id: payload.str_any(&["id"]).unwrap_or(entity_id).to_string(),
                        namespace: payload.str_or(&["namespace"], "default").to_string(),
                        title: payload.str_or(&["title"], "Synced memory").to_string(), content: payload.str_or(&["content"], "").to_string(),
                        tags: payload.arr_any(&["tags"]).map(|a| a.iter().filter_map(|v| v.as_str().map(ToString::to_string)).collect()).unwrap_or_default(),
                        created_at_ms: payload.i64_any(&["created_at_ms"]).unwrap_or(ts),
                        updated_at_ms: payload.i64_any(&["updated_at_ms"]).unwrap_or(ts),
                    }).map_err(|e| e.to_string()),
                    "kv" => store.set_kv(entity_id, &payload).map_err(|e| e.to_string()),
                    other_kind => store.put_module_record(other_kind, entity_id, &payload).map_err(|e| e.to_string()),
                };
                if apply_res.is_ok() {
                    let _ = store.record_sync_change(&SyncChangeRecord {
                        id: change_id.clone(), scope: scope.to_string(), entity_kind: entity_kind.to_string(),
                        entity_id: entity_id.to_string(), payload_json: payload.to_string(), created_at_ms: ts, resolved: true,
                    });
                    let _ = store.set_kv(&dedup_key, &json!({"applied_at_ms": ts}));
                    applied += 1;
                } else { skipped += 1; }
            }
            let cursor_out = if let Some(ref cv) = next_cursor_val {
                let c_str = match cv { Value::String(s) => s.clone(), other => other.to_string() };
                store.save_sync_cursor(peer_id, &c_str).storage_err()?;
                cv.clone()
            } else {
                store.get_sync_cursor(peer_id).ok().flatten()
                    .map(|s| s.parse::<i64>().map(|n| json!(n)).unwrap_or_else(|_| json!(s))).unwrap_or_else(|| json!(0))
            };
            Ok(json!({"applied": applied, "skipped": skipped, "cursor": cursor_out, "peer_id": peer_id}))
        },
        "peek_agent_command" => dispatch_peek_agent_command(store, args),
        "claim_next_agent_command" => dispatch_claim_next_agent_command(store, args),
        "release_agent_command_lease" => dispatch_release_agent_command_lease(store, args),
        "acknowledge_agent_command" => dispatch_acknowledge_agent_command(store, args),
        "promote_queued_assistant_turn" | "apply_pending_task_notice" => Ok(Value::Null),
        "reconcile_room_routing" => dispatch_reconcile_room_routing(suite, args),
        "read_conversation_part_derivation" => dispatch_read_conversation_part_derivation(store, args),
        "read_conversation_tool_source_range" => dispatch_read_conversation_tool_source_range(store, args),
        "begin_receive_assistant_run_terminal" => dispatch_begin_receive_assistant_run_terminal(store, args),
        "stage_assistant_run_terminal_manifest" => dispatch_stage_assistant_run_terminal_manifest(store, args),
        "commit_received_assistant_run_terminal" => dispatch_commit_received_assistant_run_terminal(store, args),
        "list_conversation_auxiliary_sources" => dispatch_list_conversation_auxiliary_sources(store, args),
        "execute_ui_tool" => dispatch_execute_ui_tool(store, args),
        "apply_active_permission_policy" => dispatch_apply_active_permission_policy(store, args),
        "load_mobile_task_wake_plan" => dispatch_load_mobile_task_wake_plan(suite, args),
        "request_task_cancellation" => dispatch_request_task_cancellation(store, suite, args),
        "execute_task_cancellation_for_effect" => dispatch_execute_task_cancellation_for_effect(store, suite, args),
        "inspect_cancellation_process_owners" => dispatch_inspect_cancellation_process_owners(args),
        "validate_cancellation_process_observations" => dispatch_validate_cancellation_process_observations(args),
        "queue_task_guidance" => dispatch_queue_task_guidance(store, args),
        "receive_remote_expert_parent_admission" => dispatch_receive_remote_expert_parent_admission(store, args),
        "read_admitted_remote_run_identity" => dispatch_read_admitted_remote_run_identity(store, args),
        "load_run_identity" => {
            if let Some(rid) = args.str_non_empty(&["run_id", "id"]) {
                if let Some(saved) = store.kv_opt(&format!("run_identity:{rid}")) {
                    return Ok(json!({"run_id": rid, "conversation_id": saved.str_or(&["conversation_id"], "")}));
                }
            }
            Ok(Value::Null)
        },
        "read_expert_exchange_capability" => Ok(json!({
            "supported": true, "version": 1, "tool": { "type": "function", "function": { "name": "delegate_expert",
            "description": "Delegate a focused task to a joined expert in the current room.",
            "parameters": {"type": "object", "properties": {"expert_id": {"type": "string"}, "task": {"type": "string"}}, "required": ["expert_id", "task"]}
            } }, "delegation_tool": {"name": "delegate_to_expert", "enabled": true, "main_only": true},
            "features": {"main_agent_delegation": true, "inline_expert_mentions": true, "rejoin": true}
        })),
        "load_child_instructions" => {
            let conv_id = args.get("conversation_id").or_else(|| args.pointer("/input/conversation_id")).and_then(Value::as_str).unwrap_or("");
            Ok((!conv_id.is_empty()).then(|| store.kv_opt(&format!("child_instructions:{conv_id}"))).flatten().unwrap_or(Value::Null))
        },
        "encode_host_worker_identity" => {
            let input = args.get("input").unwrap_or(args);
            let nonce = input.get("identity").or_else(|| args.get("identity")).and_then(|i| i.str_non_empty(&["nonce"])).map(ToString::to_string).unwrap_or_else(new_id);
            let owner = pick_str(&[input, args], &["lease_owner", "owner"]).map(ToString::to_string).unwrap_or_else(|| format!("owner:{nonce}"));
            let gen = pick_str(&[input, args], &["worker_generation"]).map(ToString::to_string).unwrap_or_else(|| format!("gen:{nonce}"));
            Ok(json!({"worker_generation": gen, "lease_owner": owner}))
        },
        "load_session_goal_projection" => {
            let conv_id = args.str_or(&["conversation_id", "session_id", "id"], "");
            let canonical = resolve_canonical_session_id(store, conv_id);
            let (mut goal, projection) = store.with_read_snapshot(|view| {
                let state = crate::conversation_goals::snapshot(view, &canonical)?;
                if !state.current.is_null() { return Ok((state.current, state.projection)); }
                // Published standalone plans can have an explicit v2 mapping.
                let mapped = view.get_kv(&format!("goal_for_conv:{canonical}"))?;
                let id = mapped.as_ref().and_then(Value::as_str).unwrap_or(&canonical);
                if view.goal_binding(id)?.is_some() { return Ok((Value::Null, state.projection)); }
                Ok((view.get_module_record::<Value>("goal", id)?.unwrap_or_default(), state.projection))
            }).storage_err()?;
            if goal.is_null() { return Ok(Value::Null); }
            let status = goal.str_or(&["controlState","status"], "pending").to_owned();
            goal["conversation_id"] = json!(conv_id);
            Ok(json!({"conversation_id": conv_id, "active_goal":goal, "goal":goal, "status":status,
                "steps":[], "goal_projection":projection}))
        },
        "step_compaction_summary" => dispatch_step_compaction_summary(args),
        "evaluate_compaction_maintenance" => dispatch_evaluate_compaction_maintenance(args),
        "load_auxiliary_source_slot" => dispatch_load_auxiliary_source_slot(store, args),
        "auxiliary_invocation" => dispatch_auxiliary_invocation(store, args),
        "register_source_submission" => dispatch_register_source_submission(store, args),
        "reject_source_submission" => dispatch_reject_source_submission(store, args),
        "read_source_submission_receipt" => dispatch_read_source_submission_receipt(store, args),
        "begin_assistant_turn" | "begin_automation_assistant_turn" => dispatch_begin_assistant_turn(store, suite, cmd_type, args),
        "claim_committed_host_requests" => dispatch_claim_committed_host_requests(store, args),
        "load_committed_host_requests" => dispatch_load_committed_host_requests(store, args),
        "reduce_and_accept_host_response" => dispatch_reduce_and_accept_host_response(store, args),
        "reduce_and_commit_active_submission" => dispatch_reduce_and_commit_active_submission(store, args),
        "local_run_message_admission_head" => dispatch_local_run_message_admission_head(store, args),
        "read_run_message_admissions" => dispatch_read_run_message_admissions(store, args),
        "run_message_admission_reception_state" => dispatch_run_message_admission_reception_state(store, args),
        "receive_run_message_admissions" => dispatch_receive_run_message_admissions(store, args),
        "local_run_assistant_journal_heads" => dispatch_local_run_assistant_journal_heads(store, args),
        "local_assistant_journal_head" => dispatch_local_assistant_journal_head(store, args),
        "open_assistant_journal_snapshot" => dispatch_open_assistant_journal_snapshot(args),
        "release_assistant_journal_snapshot" => Ok(json!({"ok": true})),
        "read_assistant_journal" => dispatch_read_assistant_journal(store, args),
        "read_assistant_journal_record_chunk" => dispatch_read_assistant_journal_record_chunk(store, args),
        "assistant_journal_reception_state" => dispatch_assistant_journal_reception_state(store, args),
        "next_assistant_journal_content" => dispatch_next_assistant_journal_content(store, args),
        "receive_assistant_journal_record" => dispatch_receive_assistant_journal_record(store, args),
        "local_assistant_run_terminal_seal" => dispatch_local_assistant_run_terminal_seal(store, args),
        "read_local_assistant_run_terminal_manifest" => dispatch_read_local_assistant_run_terminal_manifest(store, args),
        "load_run_delivery_ownership" => dispatch_load_run_delivery_ownership(store, args),
        "prepare_run_effect_recovery" => Ok(json!({"rebound_count": 0})),
        "load_runtime_effect_work_schedule" => dispatch_load_runtime_effect_work_schedule(store, args),
        "recover_expired_run_deliveries" => dispatch_recover_expired_run_deliveries(store, args),
        "load_host_execution_state" => dispatch_load_host_execution_state(store, args),
        "heartbeat_effect_delivery" => dispatch_heartbeat_effect_delivery(store, args),
        "inspect_run_process_owners" => dispatch_inspect_run_process_owners(store, args),
        "validate_run_process_observations" => Ok(Value::Bool(false)),
        "upsert_permission_grant" => {
            let input = args.get("input").unwrap_or(args);
            let grant_src = input.get("grant").unwrap_or(input);
            let raw_conv_id = pick_str_non_empty(&[input, args, grant_src], &["conversation_id"])
                .or_else(|| grant_src.ptr_str_non_empty(&["/target/conversation_id"])).unwrap_or("global");
            let conv_id_owned = if raw_conv_id == "global" {
                "global".to_string()
            } else {
                crate::runtime_state::resolve_canonical_session_id(store, raw_conv_id)
            };
            let conv_id = conv_id_owned.as_str();
            let grant_id = pick_str_non_empty(&[grant_src, input], &["id", "grant_id"]).map(ToString::to_string).unwrap_or_else(new_id);
            let ts = now_ms();
            let raw_ws = pick_str_non_empty(&[grant_src, input], &["workspace_root"]).map(PathBuf::from)
                .or_else(|| (conv_id != "global").then(|| store.get_session(conv_id).ok().flatten()
                    .map(|s| PathBuf::from(&s.workspace_root)).filter(|p| !p.as_os_str().is_empty())).flatten())
                .unwrap_or_else(|| suite.workspace_root.clone());
            let canonical_ws = std::fs::canonicalize(&raw_ws).unwrap_or(raw_ws).display().to_string();
            let mut grant = grant_src.clone();
            if let Some(obj) = grant.as_object_mut() {
                obj.insert("id".into(), json!(grant_id));
                obj.insert("grant_id".into(), json!(grant_id));
                obj.insert("conversation_id".into(), json!(conv_id));
                if conv_id != "global" { obj.entry("session_id".to_string()).or_insert_with(|| json!(conv_id)); }
                obj.entry("workspace_root".to_string()).or_insert_with(|| json!(canonical_ws));
                obj.entry("explicitly_approved".to_string()).or_insert_with(|| json!(true));
                obj.entry("active".to_string()).or_insert_with(|| json!(true));
                obj.insert("updated_at_ms".into(), json!(ts));
                obj.entry("created_at_ms".to_string()).or_insert_with(|| json!(ts));
                if !obj.get("rule").is_some_and(|v| v.is_object()) {
                    if let Some(tool_pattern) = obj.str_non_empty(&["tool_pattern", "capability_pattern", "tool", "capability_id"]).map(ToString::to_string) {
                        let action = match obj.str_or(&["decision", "action"], "allow").trim().to_ascii_lowercase().as_str() {
                            "deny" | "block" | "reject" => nola_types::PermissionAction::Deny,
                            "ask" | "prompt" => nola_types::PermissionAction::Ask,
                            _ => nola_types::PermissionAction::Allow,
                        };
                        let resource_pattern = obj.str_non_empty(&["resource_pattern", "resource"]).filter(|&s| s != "*").map(ToString::to_string);
                        if let Ok(rule_val) = serde_json::to_value(nola_types::PermissionRule {
                            scope: nola_types::RuleScope::User, action, tool_pattern, resource_pattern,
                        }) { obj.insert("rule".into(), rule_val); }
                    }
                }
            }
            let key = format!("conv_grants:{conv_id}");
            let mut grants = store.kv_arr(&key);
            if let Some(existing) = grants.iter_mut().find(|g| g.str_any(&["id", "grant_id"]) == Some(grant_id.as_str())) {
                *existing = grant.clone();
            } else { grants.push(grant.clone()); }
            store.set_kv(&key, &Value::Array(grants.clone())).storage_err()?;
            let _ = store.put_module_record("permission_grant", &grant_id, &grant);
            Ok(json!({"ok": true, "conversation_id": conv_id, "grant_id": grant_id, "grant": grant, "grants": grants}))
        },
        "revoke_permission_grant" => {
            let input = args.get("input").unwrap_or(args);
            let raw_conv_id = pick_str_non_empty(&[input, args], &["conversation_id"]).unwrap_or("global");
            let conv_id_owned = if raw_conv_id == "global" {
                "global".to_string()
            } else {
                crate::runtime_state::resolve_canonical_session_id(store, raw_conv_id)
            };
            let conv_id = conv_id_owned.as_str();
            let grant_id = pick_str(&[input, args], &["grant_id", "id"]);
            let tool = input.str_any(&["tool", "tool_pattern", "tool_name"]);
            let grant_matches_tool = |g: &Value, t: &str| {
                g.str_any(&["tool", "tool_pattern", "tool_name", "capability_pattern", "capability_id"]) == Some(t)
                    || g.get("rule").and_then(|r| r.str_any(&["tool_pattern", "tool", "tool_name"])) == Some(t)
            };
            let key = format!("conv_grants:{conv_id}");
            let mut grants = store.kv_arr(&key);
            let before = grants.len();
            grants.retain(|g| {
                if let Some(gid) = grant_id { g.str_any(&["id", "grant_id"]) != Some(gid) }
                else if let Some(t) = tool { !grant_matches_tool(g, t) } else { true }
            });
            let mut revoked = grants.len() < before;
            store.set_kv(&key, &Value::Array(grants.clone())).storage_err()?;
            if let Some(gid) = grant_id {
                revoked |= store.delete_module_record("permission_grant", gid).unwrap_or(false);
            } else if let Some(t) = tool {
                for rec in store.list_module_records::<Value>("permission_grant").unwrap_or_default() {
                    let Some(rec_id) = rec.str_any(&["id", "grant_id"]).map(ToString::to_string) else { continue };
                    let rec_session = rec.str_non_empty(&["session_id", "conversation_id"]).filter(|&s| s != "global");
                    if grant_matches_tool(&rec, t) && (conv_id == "global" || rec_session.is_none() || rec_session == Some(conv_id)) {
                        revoked |= store.delete_module_record("permission_grant", &rec_id).unwrap_or(false);
                    }
                }
            }
            if let Some(target_rule) = grant_id.or(tool) {
                let _ = store.with_write_tx(|tx| {
                    let mut updated = tx.get_kv("permission_rules")?.unwrap_or_else(|| json!([]));
                    let arr_opt = if updated.is_array() { updated.as_array_mut() }
                        else { updated.get_mut("rules").and_then(Value::as_array_mut) };
                    if let Some(arr) = arr_opt {
                        let before_rules = arr.len();
                        arr.retain(|item| {
                            if let Some(gid) = grant_id { item.str_non_empty(&["id"]) != Some(gid) }
                            else if let Some(t) = tool { item.str_non_empty(&["tool_pattern", "tool", "tool_name", "capability_pattern", "capability_id", "matcher"]) != Some(t) }
                            else { item.str_non_empty(&["id"]) != Some(target_rule) }
                        });
                        if arr.len() < before_rules {
                            revoked = true;
                            tx.set_kv("permission_rules", &updated)?;
                        }
                    }
                    Ok(())
                });
            }
            let affected = if conv_id == "global" { Vec::new() } else { vec![conv_id.to_string()] };
            crate::security_policy::clear_hub_session_grants(store, &affected, conv_id == "global");
            Ok(json!({"ok": true, "conversation_id": conv_id, "grant_id": grant_id, "revoked": revoked, "grants": grants}))
        },
        "import_conversation_transcript" => {
            let input = args.get("input").unwrap_or(args);
            let conv_id = pick_str_non_empty(&[input, args], &["conversation_id", "conversationID", "id"])
                .map(str::to_owned).unwrap_or_else(new_id);
            let cursor = store.latest_event_sequence(&conv_id).storage_err()?;
            let existing = store.get_session(&conv_id).storage_err()?;
            let existing_count = crate::web_api::history_summary(store, &conv_id).total;
            if let Some(expected) = input.u64_any(&["expected_message_count", "expectedMessageCount"]) {
                if expected != existing_count as u64 {
                    return Err(("conflict", format!("expected_message_count {expected} does not match existing count {existing_count}")));
                }
            }
            let ts = input.i64_any(&["imported_at_ms", "importedAtMs"]).unwrap_or_else(now_ms);
            let entries = input.arr_any(&["messages", "transcript", "entries"]).map(Vec::as_slice).unwrap_or_default();
            let imported_count = entries.len();
            let total_count = existing_count + imported_count;
            let (sess, next_rev) = store.with_write_tx(|tx| {
                let session = tx.get_session(&conv_id)?;
                if existing.is_some() != session.is_some() || tx.latest_event_sequence(&conv_id)? != cursor { return Ok(None); }
                let mut sess = session.unwrap_or_else(|| Session {
                    id: conv_id.clone(), title: input.str_non_empty(&["title"]).unwrap_or("Imported Conversation").to_owned(),
                    workspace_root: input.str_any(&["workspace_root"]).map(str::to_owned)
                    .unwrap_or_else(|| suite.workspace_root.display().to_string()), model_connection: None, model_id: None, created_at_ms: ts,
                    updated_at_ms: ts,
                });
                sess.updated_at_ms = ts;
                tx.upsert_session(&sess)?;
                for entry in entries {
                    let role = entry.str_or(&["role"], "user");
                    let text = entry.str_or(&["content", "text"], "");
                    let parts = entry.arr_any(&["parts"]);
                    let content = if text.is_empty() {
                        parts.into_iter().flatten().filter_map(|p| p.str_any(&["content_text", "contentText", "text"]))
                            .collect::<Vec<_>>().join("\n")
                    } else { text.to_owned() };
                    let kind = if role.eq_ignore_ascii_case("assistant") { "assistant_message" } else { "user_message" };
                    let mut payload = json!({"role":role, "imported":true});
                    payload["content"] = Value::String(content);
                    if let Some(id) = entry.str_any(&["id"]) { payload["id"] = json!(id); }
                    if let Some(parts) = parts { payload["parts"] = Value::Array(parts.clone()); }
                    if let Some(created) = entry.i64_any(&["created_at_ms", "createdAtMs"]) { payload["created_at_ms"] = json!(created); }
                    tx.append_event(&conv_id, kind, payload, 50_000)?;
                }
                let key = crate::web_api::session_meta_key(&conv_id);
                let mut meta = tx.get_kv(&key)?.unwrap_or_else(|| json!({"isPinned":false,"configurationRevision":1}));
                let next = meta.i64_any(&["revision"]).unwrap_or(1).checked_add(i64::from(imported_count > 0))
                    .ok_or_else(|| nola_store::StoreError::Other("conversation revision overflow".into()))?;
                meta.as_object_mut().ok_or_else(|| nola_store::StoreError::Other("invalid conversation metadata".into()))?
                    .insert("revision".into(), json!(next));
                tx.set_kv(&key, &meta)?;
                Ok(Some((sess, next)))
            }).storage_err()?.ok_or(("conflict", "conversation changed during import".into()))?;
            let conv_json = crate::web_api::session_to_conversation_json(store, &sess);
            Ok(json!({
                "ok": true, "conversation_id": conv_id, "appended_message_count": imported_count, "imported_count": imported_count,
                "message_count": total_count, "conversation_revision": next_rev, "conversation": conv_json
            }))
        },
        "admit_host_output" => {
            const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
            const PRODUCT_DEFAULT_OUTPUT_TOKENS: u64 = 16_384;
            let input = args.val_any(&["arguments", "input"]).unwrap_or(args);
            let routes = input.arr_any(&["routes"]).ok_or(("invalid_argument", "missing 'routes' array".into()))?;
            if routes.is_empty() { return Err(("invalid_argument", "routes array must not be empty".into())); }
            let mut min_known_cap: Option<u64> = None;
            for entry in routes {
                let route = entry.get("route").and_then(Value::as_object)
                    .ok_or(("invalid_argument", "route entry missing 'route' object".into()))?;
                if let Some(max_out_val) = entry.get("max_output_tokens").filter(|v| !v.is_null()) {
                    let cap = max_out_val.as_u64().ok_or(("invalid_argument", "max_output_tokens must be a positive integer".into()))?;
                    if cap == 0 { return Err(("invalid_argument", "max_output_tokens must be greater than zero".into())); }
                    min_known_cap = Some(min_known_cap.map_or(cap, |cur| cur.min(cap)));
                }
                match route.req_str(&["kind"], "invalid_argument", "route missing 'kind'")? {
                    "http" => {
                        let proto = route.str_or(&["protocol"], "");
                        if !matches!(proto, "chat_completions" | "responses" | "anthropic" | "gemini" | "siwc_responses" | "openai_chat" | "openai_responses") {
                            return Err(("invalid_argument", format!("unsupported http route protocol '{proto}'")));
                        }
                        if let Some(cs) = route.get("credential_source").and_then(Value::as_object) {
                            match cs.str_or(&["kind"], "") {
                                "none" if cs.len() > 1 => return Err(("invalid_argument", "credential_source kind 'none' cannot include extra fields".into())),
                                "ephemeral" => {
                                    let digest = route.str_or(&["credential_sha256"], "");
                                    if digest.is_empty() || digest.eq_ignore_ascii_case(EMPTY_SHA256) {
                                        return Err(("invalid_argument", "empty credential_sha256 cannot use ephemeral credential_source".into()));
                                    }
                                }
                                "none" | "keychain" | "vault" | "account" | "profile" | "siwc" | "env" => {}
                                other => return Err(("invalid_argument", format!("unsupported credential_source kind '{other}'"))),
                            }
                        }
                    }
                    "native" if route.str_or(&["adapter"], "").trim().is_empty() => {
                        return Err(("invalid_argument", "native route missing 'adapter'".into()));
                    }
                    "native" => {}
                    other => return Err(("invalid_argument", format!("unsupported route kind '{other}'"))),
                }
            }
            let preference = input.get("preference").ok_or(("invalid_argument", "missing 'preference'".into()))?;
            let resolved = if preference.as_str() == Some("default") {
                match min_known_cap {
                    Some(cap) => json!({"source": "known_capability_default", "tokens": cap}),
                    None => json!({"source": "product_default", "tokens": PRODUCT_DEFAULT_OUTPUT_TOKENS}),
                }
            } else if let Some(explicit) = preference.u64_any(&["explicit"]) {
                if explicit == 0 { return Err(("invalid_argument", "explicit output preference must be greater than zero".into())); }
                if let Some(cap) = min_known_cap.filter(|&c| explicit > c) {
                    return Err(("invalid_argument", format!("explicit output preference ({explicit}) exceeds route max_output_tokens ({cap})")));
                }
                json!({"source": "explicit_preference", "tokens": explicit})
            } else { return Err(("invalid_argument", "unsupported host output preference".into())); };
            Ok(json!({"version": 1, "routes": routes, "resolved": resolved}))
        },
        "load_task_guidance_receipt" => {
            let key_id = args.req_str(&["receipt_id", "task_id", "conversation_id", "id"], "invalid_argument", "missing receipt_id/task_id/conversation_id")?;
            let found = store.get_kv(&format!("task_guidance_receipt:{key_id}")).storage_err()?;
            Ok(json!({"id": key_id, "found": found.is_some(), "receipt": found.unwrap_or(Value::Null)}))
        },
        "submit_task_guidance" => {
            let input = args.get("input").unwrap_or(args);
            let receipt_id = input.str_any(&["receipt_id", "id"]).filter(|s| !s.trim().is_empty()).map(ToString::to_string)
                .unwrap_or_else(new_id);
            let task_id = pick_str(&[input, args], &["task_id"]);
            let conv_id = pick_str(&[input, args], &["conversation_id"]);
            let guidance = input.get("guidance").or_else(|| input.get("content")).or_else(|| input.get("message")).cloned()
                .unwrap_or(Value::Null);
            let ts = now_ms();
            let receipt = json!({
                "receipt_id": receipt_id, "task_id": task_id, "conversation_id": conv_id, "guidance": guidance, "status": "accepted",
                "submitted_at_ms": ts
            });
            store.set_kv(&format!("task_guidance_receipt:{receipt_id}"), &receipt).storage_err()?;
            if let Some(tid) = task_id { let _ = store.set_kv(&format!("task_guidance_receipt:{tid}"), &receipt); }
            if let Some(cid) = conv_id { let _ = store.set_kv(&format!("task_guidance_receipt:{cid}"), &receipt); }
            Ok(json!({"ok": true, "receipt_id": receipt_id, "receipt": receipt}))
        },
        "request_owned_cancellation" => {
            let input = args.get("input").unwrap_or(args);
            let target_id = pick_str(&[input, args], &["run_id", "task_id", "conversation_id", "id"]).unwrap_or("default");
            let ts = now_ms();
            let rec = json!({"target_id": target_id, "reason": input.get("reason").cloned().unwrap_or(Value::Null), "requested_at_ms": ts});
            store.set_kv(&format!("cancel_requested:{target_id}"), &rec).storage_err()?;
            let _ = store.set_kv(&format!("owned_cancellation:{target_id}"), &rec);
            Ok(json!({"ok": true, "cancelled": true, "requested": true, "target_id": target_id, "requested_at_ms": ts}))
        },
        "current_run" => {
            let conv_id = args.str_or(&["conversation_id", "id"], "");
            let found = (!conv_id.is_empty()).then(|| store.kv_opt(&format!("current_run:{conv_id}"))).flatten().filter(|v| !v.is_null());
            Ok(json!({"conversation_id": conv_id, "active": found.is_some(), "run": found.unwrap_or(Value::Null)}))
        },
        "query_canonical_history" => {
            let conv_id = args.req_str(&["conversation_id", "id"], "invalid_argument", "missing 'conversation_id'")?;
            let after_seq = args.i64_any(&["after_seq"]);
            let before_seq = args.i64_any(&["before_seq"]);
            let offset = args.u64_any(&["offset"]).unwrap_or(0) as usize;
            let limit = args.u64_any(&["limit"]).unwrap_or(200).clamp(1, 2000) as usize;
            let (msgs, events) = crate::web_api::reconstruct_v2_messages(store, conv_id);
            let latest_seq = events.last().and_then(|e| e.i64_any(&["seq"])).unwrap_or(0);
            let filtered: Vec<Value> = msgs.into_iter().filter(|m| {
                    let sq = m.i64_any(&["seq"]).unwrap_or(0);
                    after_seq.is_none_or(|a| sq > a) && before_seq.is_none_or(|b| sq < b)
                }).collect();
            let total = filtered.len();
            let start = offset.min(total);
            let end = (start + limit).min(total);
            let page = filtered[start..end].to_vec();
            Ok(json!({"conversation_id": conv_id, "messages": page, "total": total, "has_more": end < total, "latest_seq": latest_seq}))
        },
        "local_run_context_usage" => {
            if let Some(identity) = args.get("identity").filter(|v| v.is_object()) {
                let conv_id = identity.str_any(&["conversation_id"]).filter(|s| !s.trim().is_empty())
                    .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
                let run_id = identity.str_or(&["run_id", "submission_id"], "");
                if !run_id.is_empty() {
                    if let Ok(Some(saved)) = store.get_kv(&format!("run_context_usage:{conv_id}:{run_id}"))
                    { return Ok(saved); }
                }
                return Ok(Value::Null);
            }
            let conv_id = args.req_str(&["conversation_id", "id"], "invalid_argument", "missing 'conversation_id'")?;
            let conv_id = resolve_canonical_session_id(store, conv_id);
            let (_, rev) = read_permission_state(store, Some(&conv_id));
            let mut usage = build_context_usage_json(store, &conv_id, rev);
            if let (Some(obj), Some(run_id)) = (usage.as_object_mut(), args.str_any(&["run_id"])) {
                obj.insert("run_id".into(), json!(run_id));
            }
            Ok(usage)
        },
        "read_conversation_tool_sources" => {
            let owner = args.get("owner");
            let conv_id = args.str_any(&["conversation_id", "id"]).or_else(|| owner.and_then(|o| o.str_any(&["conversation_id", "id"])))
                .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let conv_id = resolve_canonical_session_id(store, conv_id);
            let limits = nola_store::conversation_access::bot_capabilities(store, &conv_id).storage_err()?;
            let workspace = crate::turn_context::live_turn_workspace(store, &conv_id, &suite.workspace_root)?;
            let mcp_servers: Vec<_> = effective_mcp_servers(store, &workspace).storage_err()?
                .into_iter().filter(|s| limits.allows_mcp(&s.id)).collect();
            let data_sources = crate::web_api::conversation_data_source_catalog(suite, &limits).storage_err()?;
            let bound = store.get_kv(&format!("conv_data_sources:{conv_id}")).ok().flatten().unwrap_or_else(|| json!([]));
            Ok(json!({
                "conversation_id": conv_id, "mcp_servers": mcp_servers, "data_sources": data_sources, "bound_sources": bound, "claims": []
            }))
        },
        "begin_archive_restore" => {
            let input = args.get("input").unwrap_or(args);
            let restore_id = input.str_non_empty(&["restore_id", "id"]).map(str::to_owned).unwrap_or_else(new_id);
            let cur_rev = store.kv_u64("archive_directory_revision", 1);
            if let Some(exp_rev) = input.u64_any(&["expected_directory_revision"]).filter(|&e| e != cur_rev) {
                return Err(("revision_conflict", format!("archive directory revision conflict: expected {exp_rev}, actual {cur_rev}")));
            }
            let ts = input.i64_any(&["created_at_ms"]).unwrap_or_else(now_ms);
            let initial_digest = sha256_hex(b"");
            let rec = json!({
                "restore_id": restore_id, "archive_id": input.get("archive_id").cloned().unwrap_or(Value::Null),
                "status": "in_progress", "started_at_ms": ts, "next_sequence": 0u64,
                "manifest_digest": initial_digest, "completed": false, "entries": []
            });
            store.set_kv(&format!("archive_restore:{restore_id}"), &rec).storage_err()?;
            let _ = store.set_kv("archive_restore_active", &json!(restore_id));
            Ok(json!({
                "ok": true, "restore_id": restore_id, "next_sequence": 0u64,
                "manifest_digest": initial_digest, "completed": false, "status": "in_progress", "restore": rec
            }))
        },
        "commit_archive_restore" => {
            let input = args.get("input").unwrap_or(args);
            let restore_id = pick_str(&[input, args], &["restore_id", "id"]).map(ToString::to_string)
                .or_else(|| store.kv_str("archive_restore_active")).ok_or(("invalid_argument", "missing 'restore_id'".into()))?;
            let cur_rev = store.kv_u64("archive_directory_revision", 1);
            if let Some(exp_rev) = input.u64_any(&["expected_directory_revision"]).filter(|&e| e != cur_rev) {
                return Err(("revision_conflict", format!("archive directory revision conflict: expected {exp_rev}, actual {cur_rev}")));
            }
            let existing = store.kv_opt(&format!("archive_restore:{restore_id}")).unwrap_or_else(|| json!({}));
            let entries = existing.arr_any(&["entries"]).cloned().unwrap_or_default();
            if let Some(exp_count) = input.u64_any(&["expected_entry_count"]).filter(|&e| e != entries.len() as u64) {
                return Err(("invalid_argument", format!("archive entry count mismatch: expected {exp_count}, actual {}", entries.len())));
            }
            if let (Some(exp), Some(cur)) = (input.str_any(&["manifest_digest"]), existing.str_any(&["manifest_digest"])) {
                if exp != cur { return Err(("invalid_argument", "archive manifest digest mismatch".into())); }
            }
            let (mut conversation_count, mut message_count) = (0u64, 0u64);
            let mut consumed_uploads: Vec<String> = Vec::new();
            let mut cleared_tool_source_keys: HashSet<String> = HashSet::new();
            // Clear existing local conversations & stale tool_sources before committing the restored snapshot
            // so restoring an archive replaces collections cleanly instead of duplicating messages (2x/3x).
            if let Ok(existing_sessions) = store.list_sessions(100_000) {
                for existing_sess in existing_sessions {
                    let _ = store.delete_session(&existing_sess.id);
                    let _ = store.delete_kv(&format!("conv_settings:{}", existing_sess.id));
                    let _ = store.delete_kv(&crate::web_api::session_meta_key(&existing_sess.id));
                }
            }
            if let Ok(existing_sources) = store.list_kv_prefix("tool_sources:") {
                for (k, _) in existing_sources {
                    let _ = store.delete_kv(&k);
                }
            }
            for entry in &entries {
                match entry.str_any(&["kind"]) {
                    Some("profile") => if let Some(prof) = entry.get("profile") {
                        let conv_id = prof.str_non_empty(&["id", "conversation_id"]).map(ToString::to_string).unwrap_or_else(new_id);
                        let created_at_ms = prof.i64_any(&["created_at_ms"]).unwrap_or_else(now_ms);
                        let mut session = Session {
                            id: conv_id.clone(), title: prof.str_or(&["title"], "Restored conversation").to_string(),
                            workspace_root: suite.workspace_root.display().to_string(), model_connection: None, model_id: None,
                            created_at_ms, updated_at_ms: prof.i64_any(&["updated_at_ms"]).unwrap_or(created_at_ms),
                        };
                        let settings = prof.get("settings_json").filter(|v| !v.is_null()).and_then(parse_json_or_val);
                        if let Some(Value::Object(mut fields)) = settings {
                            crate::conversation_model::Selections::default().absorb(store, &mut session, &mut fields);
                            let _ = store.set_kv(&format!("conv_settings:{conv_id}"), &json!(Value::Object(fields).to_string()));
                        }
                        store.upsert_session(&session).storage_err()?;
                        conversation_count += 1;
                    },
                    Some("message") => {
                        let conv_id = entry.str_or(&["conversationID", "conversation_id"], "");
                        if let Some(msg) = entry.get("message") {
                            let mut upload_map = std::collections::HashMap::new();
                            for up in entry.arr_any(&["uploads"]).into_iter().flatten() {
                                let (uid, pid, field) = (up.str_or(&["uploadID", "upload_id"], ""), up.str_or(&["partID", "part_id"], ""), up.str_or(&["field"], "content_text"));
                                if !uid.is_empty() && !pid.is_empty() {
                                    consumed_uploads.push(uid.to_string());
                                    if let Some(body) = store.kv_opt(&format!("content_upload:{uid}")).and_then(|u| u.str_any(&["content"]).map(ToString::to_string)) {
                                        upload_map.insert((pid.to_string(), field.to_string()), body);
                                    }
                                }
                            }
                            let (mut restored_parts, mut text_segments) = (Vec::new(), Vec::new());
                            for p in msg.arr_any(&["parts"]).into_iter().flatten() {
                                let mut p_obj = p.clone();
                                let pid = p.str_or(&["id"], "").to_string();
                                let resolved_text = upload_map.get(&(pid.clone(), "content_text".into()))
                                    .or_else(|| upload_map.get(&(pid.clone(), "contentText".into()))).cloned()
                                    .unwrap_or_else(|| p.str_or(&["content_text", "contentText"], "").to_string());
                                let resolved_json = upload_map.get(&(pid.clone(), "content_json".into()))
                                    .or_else(|| upload_map.get(&(pid, "contentJson".into()))).cloned()
                                    .or_else(|| p.str_any(&["content_json", "contentJson"]).map(ToString::to_string));
                                if let Some(obj) = p_obj.as_object_mut() {
                                    obj.insert("content_text".into(), json!(resolved_text));
                                    if let Some(j) = resolved_json { obj.insert("content_json".into(), json!(j)); }
                                }
                                if p.str_or(&["kind"], "text") == "text" && !resolved_text.is_empty() { text_segments.push(resolved_text); }
                                restored_parts.push(p_obj);
                            }
                            if !conv_id.is_empty() {
                                let role = msg.str_or(&["role"], "user");
                                let event_kind = match role { "user" => "user_message", "system" => "system_message", _ => "assistant_message" };
                                let msg_id = msg.str_non_empty(&["id"]).map(ToString::to_string).unwrap_or_else(new_id);
                                let mut payload = json!({
                                    "id": msg_id, "message_id": msg_id, "role": role,
                                    "content": text_segments.join("\n"), "parts": restored_parts,
                                    "status": msg.get("status").cloned().unwrap_or_else(|| json!("completed")),
                                    "ordinal": msg.get("ordinal").cloned().unwrap_or(Value::Null),
                                    "created_at_ms": msg.val_any(&["created_at_ms", "createdAtMs"]).cloned().unwrap_or_else(|| json!(now_ms())),
                                    "completed_at_ms": msg.val_any(&["completed_at_ms", "completedAtMs"]).cloned().unwrap_or(Value::Null)
                                });
                                if let Some(run_id) = msg.val_any(&["run_id", "runID"]).filter(|v| !v.is_null()) {
                                    payload["run_id"] = run_id.clone();
                                }
                                let _ = store.append_event(conv_id, event_kind, payload, 50_000);
                                append_projection_event(store, conv_id, json!({"type": "invalidate_projection", "revision": cur_rev + 1}));
                            }
                        }
                        message_count += 1;
                    }
                    Some("part_derivation") => if let Some(record) = entry.get("record") {
                        let (cid, mid, pid) = owner_triplet(&record["target"]["owner"]);
                        if !cid.is_empty() && !mid.is_empty() && !pid.is_empty() {
                            let _ = store.set_kv(&format!("part_derivation:{cid}:{mid}:{pid}"), record);
                        }
                    },
                    Some("tool_source") => if let Some(claim) = entry.get("claim") {
                        let (cid, mid, pid) = owner_triplet(&claim["owner"]);
                        let uid = entry.str_or(&["uploadID", "upload_id"], "");
                        if !uid.is_empty() { consumed_uploads.push(uid.to_string()); }
                        let body_json = if uid.is_empty() { String::new() } else {
                            store.kv_opt(&format!("content_upload:{uid}")).and_then(|u| u.str_any(&["content"]).map(ToString::to_string)).unwrap_or_default()
                        };
                        if !cid.is_empty() && !mid.is_empty() && !pid.is_empty() {
                            let key = format!("tool_sources:{cid}:{mid}:{pid}");
                            let mut list = if cleared_tool_source_keys.insert(key.clone()) { Vec::new() } else { store.kv_arr(&key) };
                            list.push(json!({"claim": claim, "body_json": body_json}));
                            let _ = store.set_kv(&key, &Value::Array(list));
                        }
                    },
                    _ => {}
                }
            }
            for uid in consumed_uploads {
                let _ = store.delete_kv(&format!("content_upload:{uid}"));
            }
            let next_rev = cur_rev + 1;
            let rec = json!({
                "restore_id": restore_id, "status": "committed", "revision": next_rev,
                "directory_revision": next_rev, "conversation_count": conversation_count, "message_count": message_count, "completed": true,
                "committed_at_ms": input.i64_any(&["committed_at_ms"]).unwrap_or_else(now_ms)
            });
            store.set_kv(&format!("archive_restore:{restore_id}"), &rec).storage_err()?;
            store.set_kv("archive_directory_revision", &json!(next_rev)).storage_err()?;
            let _ = store.set_kv("archive_restore_active", &Value::Null);
            Ok(json!({
                "ok": true, "restore_id": restore_id, "status": "committed",
                "conversation_count": conversation_count, "message_count": message_count, "directory_revision": next_rev, "revision": next_rev
            }))
        },
        "archive_directory_revision" => Ok(json!(store.kv_u64("archive_directory_revision", 1))),
        "stage_archive_manifest" => {
            let input = args.get("input").unwrap_or(args);
            if let Some(restore_id) = input.str_non_empty(&["restore_id"]) {
                let mut rec = store.get_kv(&format!("archive_restore:{restore_id}")).storage_err()?
                    .ok_or(("not_found", format!("archive restore '{restore_id}' not found")))?;
                let cur_seq = rec.u64_any(&["next_sequence"]).unwrap_or(0);
                if let Some(seq) = input.u64_any(&["sequence"]).filter(|&s| s != cur_seq) {
                    return Err(("invalid_argument", format!("expected manifest sequence {cur_seq}, got {seq}")));
                }
                let mut entries = rec.arr_any(&["entries"]).cloned().unwrap_or_default();
                let entry = input.get("entry").cloned().unwrap_or_else(|| input.clone());
                let next_digest = sha256_hex(format!("{}:{cur_seq}:{}", rec.str_or(&["manifest_digest"], ""), canonical_json_value(&entry)).as_bytes());
                entries.push(entry);
                let next_seq = cur_seq + 1;
                rec["entries"] = Value::Array(entries);
                rec["next_sequence"] = json!(next_seq);
                rec["manifest_digest"] = json!(next_digest);
                rec["completed"] = json!(false);
                store.set_kv(&format!("archive_restore:{restore_id}"), &rec).storage_err()?;
                return Ok(json!({"ok": true, "staged": true, "restore_id": restore_id, "next_sequence": next_seq, "manifest_digest": next_digest, "completed": false}));
            }
            let manifest_id = input.str_non_empty(&["manifest_id", "id"]).map(ToString::to_string).unwrap_or_else(new_id);
            let rec = json!({
                "manifest_id": manifest_id,
                "manifest": input.val_any(&["manifest", "entries"]).cloned().unwrap_or_else(|| input.clone()), "staged_at_ms": now_ms()
            });
            store.set_kv(&format!("archive_manifest:{manifest_id}"), &rec).storage_err()?;
            Ok(json!({"ok": true, "staged": true, "manifest_id": manifest_id, "manifest": rec}))
        },
        "begin_content_upload" => {
            let input = args.get("input").unwrap_or(args);
            let upload_id = input.str_non_empty(&["upload_id", "id"]).map(ToString::to_string).unwrap_or_else(new_id);
            let owner = input.get("owner").cloned().unwrap_or_else(|| json!({
                "conversation_id": input.str_or(&["conversation_id"], ""),
                "import_id": input.str_or(&["import_id"], ""),
                "part_id": input.str_or(&["part_id"], "")
            }));
            let expected_bytes = input.u64_any(&["expected_utf8_bytes", "total_bytes"]).unwrap_or(0);
            if let Some(existing) = store.kv_opt(&format!("content_upload:{upload_id}")) {
                let ex_owner = existing.get("owner").cloned().unwrap_or(Value::Null);
                let ex_expected = existing.u64_any(&["expected_utf8_bytes", "total_bytes"]).unwrap_or(0);
                if ex_owner == owner && ex_expected == expected_bytes { return Ok(upload_progress_json(&upload_id, &existing)); }
                return Err(("conflict", format!("content upload '{upload_id}' already exists with different owner or byte count")));
            }
            let ts = now_ms();
            let rec = json!({
                "upload_id": upload_id, "owner": owner, "state": "receiving",
                "expected_utf8_bytes": expected_bytes, "committed_utf8_bytes": 0u64,
                "content": "", "sealed": false, "created_at_ms": ts, "updated_at_ms": ts
            });
            store.set_kv(&format!("content_upload:{upload_id}"), &rec).storage_err()?;
            Ok(upload_progress_json(&upload_id, &rec))
        },
        "append_content_chunk" => {
            let input = args.get("input").unwrap_or(args);
            let (upload_id, mut upload) = load_content_upload(store, input, args, false)?;
            if upload.str_or(&["state"], "receiving") == "sealed" || upload.bool_any(&["sealed"]) == Some(true) {
                return Err(("invalid_state", format!("content upload '{upload_id}' is already sealed")));
            }
            let expected_bytes = upload.u64_any(&["expected_utf8_bytes"]).unwrap_or(0);
            let mut content = upload.str_or(&["content"], "").to_string();
            let text = input.str_or(&["text", "data", "chunk"], "");
            let offset_bytes = input.u64_any(&["offset_bytes"]).unwrap_or(content.len() as u64) as usize;
            let committed_now = content.len();
            if offset_bytes < committed_now {
                let end = offset_bytes.saturating_add(text.len());
                if end <= committed_now {
                    if &content.as_bytes()[offset_bytes..end] != text.as_bytes() {
                        return Err(("conflict", format!("replayed chunk at offset {offset_bytes} differs from committed bytes")));
                    }
                } else {
                    let overlap = committed_now - offset_bytes;
                    if content.as_bytes()[offset_bytes..committed_now] != text.as_bytes()[..overlap] {
                        return Err(("conflict", format!("overlapping chunk at offset {offset_bytes} differs from committed bytes")));
                    }
                    content.push_str(&text[overlap..]);
                }
            } else if offset_bytes == committed_now {
                content.push_str(text);
            } else {
                return Err(("invalid_argument", format!("chunk offset {offset_bytes} skips uncommitted bytes (current {committed_now})")));
            }
            let new_committed = content.len() as u64;
            if expected_bytes > 0 && new_committed > expected_bytes {
                return Err(("invalid_argument", format!("upload '{upload_id}' exceeds expected_utf8_bytes ({new_committed} > {expected_bytes})")));
            }
            if let Some(obj) = upload.as_object_mut() {
                obj.insert("content".into(), json!(content));
                obj.insert("committed_utf8_bytes".into(), json!(new_committed));
                obj.insert("bytes_received".into(), json!(new_committed));
                obj.insert("updated_at_ms".into(), json!(now_ms()));
            }
            store.set_kv(&format!("content_upload:{upload_id}"), &upload).storage_err()?;
            Ok(upload_progress_json(upload_id, &upload))
        },
        "seal_content_upload" => {
            let input = args.get("input").unwrap_or(args);
            let (upload_id, mut upload) = load_content_upload(store, input, args, false)?;
            let expected_bytes = upload.u64_any(&["expected_utf8_bytes"]).unwrap_or(0);
            let committed_bytes = upload.u64_any(&["committed_utf8_bytes", "bytes_received"]).unwrap_or(0);
            if expected_bytes > 0 && committed_bytes != expected_bytes {
                return Err(("invalid_state", format!("cannot seal incomplete upload '{upload_id}' ({committed_bytes}/{expected_bytes})")));
            }
            let ts = now_ms();
            if let Some(obj) = upload.as_object_mut() {
                obj.insert("state".into(), json!("sealed"));
                obj.insert("sealed".into(), json!(true));
                obj.insert("sealed_at_ms".into(), json!(ts));
                obj.insert("updated_at_ms".into(), json!(ts));
            }
            store.set_kv(&format!("content_upload:{upload_id}"), &upload).storage_err()?;
            Ok(upload_progress_json(upload_id, &upload))
        },
        "content_upload_progress" => {
            let input = args.get("input").unwrap_or(args);
            let (upload_id, u) = load_content_upload(store, input, args, true)?;
            Ok(upload_progress_json(upload_id, &u))
        },
        "read_content_upload_chunk" => {
            let input = args.get("input").unwrap_or(args);
            let (upload_id, u) = load_content_upload(store, input, args, true)?;
            let content = u.str_or(&["content"], "");
            let total = content.len();
            let offset = pick_u64(&[input, args], &["offset_bytes"]).unwrap_or(0) as usize;
            if offset > total || !content.is_char_boundary(offset) {
                return Err(("invalid_argument", format!("invalid UTF-8 offset_bytes {offset} for upload '{upload_id}' (len {total})")));
            }
            let mut end = (offset + 32 * 1024).min(total);
            while end > offset && !content.is_char_boundary(end) { end -= 1; }
            Ok(json!({
                "upload_id": upload_id, "owner": u.get("owner").cloned().unwrap_or(Value::Null),
                "offset_bytes": offset as u64, "next_offset_bytes": end as u64,
                "text": &content[offset..end], "end_of_content": end == total
            }))
        },
        "runtime_task" => {
            let (op, payload) = extract_sub_command(args);
            let input = payload.get("input").unwrap_or(payload);
            match op {
                "list_all" => Ok(Value::Array(daemon_list_records(suite, "runtime_task")?)),
                "list" => {
                    let mut tasks: Vec<Value> = daemon_list_records(suite, "runtime_task")?;
                    if let Some(cid) = pick_str(&[input, args], &["conversation_id"]) {
                        tasks.retain(|t| t.str_any(&["conversation_id"]) == Some(cid));
                    }
                    Ok(json!({"tasks": tasks, "items": tasks}))
                }
                "get" | "status" => {
                    let id = pick_str(&[input, args], &["task_id", "id"]).ok_or(("invalid_argument", "missing 'task_id'".into()))?;
                    let found = daemon_get_record::<Value>(suite, "runtime_task", id)?;
                    Ok(json!({"task_id": id, "found": found.is_some(), "task": found.unwrap_or(Value::Null)}))
                }
                "create" | "upsert" | "start" | "update" | "heartbeat" | "complete" | "cancel" => {
                    let id = input.str_non_empty(&["task_id", "id"]).map(ToString::to_string).unwrap_or_else(new_id);
                    let mut rec = daemon_get_record::<Value>(suite, "runtime_task", &id).ok().flatten()
                        .unwrap_or_else(|| json!({"id": id, "task_id": id, "created_at_ms": now_ms()}));
                    if let (Some(dst), Some(src)) = (rec.as_object_mut(), input.as_object()) {
                        for (k, v) in src {
                            if !matches!(k.as_str(), "type" | "action" | "operation" | "command") { dst.insert(k.clone(), v.clone()); }
                        }
                        dst.insert("id".into(), json!(id));
                        dst.insert("task_id".into(), json!(id));
                        let status = match op { "complete" => "completed", "cancel" => "cancelled", "start" => "running", _ => dst.str_or(&["status"], "running") }.to_string();
                        dst.insert("status".into(), json!(status));
                        dst.insert("updated_at_ms".into(), json!(now_ms()));
                    }
                    daemon_upsert_record(suite, "runtime_task", &id, &rec)?;
                    Ok(json!({"ok": true, "task_id": id, "task": rec}))
                }
                "request_owned_cancellation" => {
                    let parent_conversation_id = pick_str_non_empty(&[input, payload, args], &["parent_conversation_id", "conversation_id"])
                        .ok_or(("invalid_argument", "missing 'parent_conversation_id'".into()))?;
                    let parent_run_id = pick_str_non_empty(&[input, payload, args], &["parent_run_id", "run_id"])
                        .ok_or(("invalid_argument", "missing 'parent_run_id'".into()))?;
                    let task_id = pick_str_non_empty(&[input, payload, args], &["task_id", "id"])
                        .ok_or(("invalid_argument", "missing 'task_id'".into()))?;
                    let requested_at_ms = pick_i64(&[payload, input], &["now_ms"]).unwrap_or_else(now_ms);
                    let existing = daemon_get_record::<Value>(suite, "runtime_task", task_id)?;
                    let already_terminal = existing.as_ref().and_then(|r| r.str_any(&["status"]))
                        .is_some_and(|s| matches!(s, "completed" | "failed" | "cancelled" | "canceled"));
                    if let Some(mut rec) = existing {
                        if let Some(obj) = rec.as_object_mut() {
                            obj.insert("cancel_requested".into(), json!(true));
                            obj.insert("cancel_requested_at_ms".into(), json!(requested_at_ms));
                            if !already_terminal { obj.insert("status".into(), json!("cancelled")); }
                            obj.insert("updated_at_ms".into(), json!(requested_at_ms));
                        }
                        daemon_upsert_record(suite, "runtime_task", task_id, &rec)?;
                    }
                    Ok(json!({
                        "ok": true, "parent_conversation_id": parent_conversation_id, "parent_run_id": parent_run_id,
                        "task_id": task_id, "cancel_requested": true, "terminal": already_terminal
                    }))
                }
                "delete" => {
                    let id = pick_str(&[input, args], &["task_id", "id"]).ok_or(("invalid_argument", "missing 'task_id'".into()))?;
                    Ok(json!({"ok": true, "deleted": daemon_delete_record(suite, "runtime_task", id)?, "task_id": id}))
                }
                other => Err(("unsupported_command", format!("unsupported runtime_task operation '{other}'"))),
            }
        },
        "put_conversation_pdf_resource" => {
            let input = args.get("input").unwrap_or(args);
            let conv_id = pick_str_non_empty(&[input, args], &["conversation_id"])
                .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let conv_id = resolve_canonical_session_id(store, conv_id);
            let record = crate::conversation_resources::upload(
                store, &conv_id, input, crate::conversation_resources::Upload::PdfCommand,
            ).map_err(|e| ("invalid_argument", e))?;
            let mut result = json!({
                "ok": true, "conversation_id": conv_id, "resource_id": record["resource_id"],
                "sha256": record["sha256"], "size_bytes": record["size_bytes"],
            });
            result["resource"] = record;
            Ok(result)
        },
        "read_conversation_resource" => {
            let input = args.get("input").unwrap_or(args);
            let owner = crate::conversation_resources::optional_owner(
                pick_val(&[input, args], &["conversation_id"]),
            )?;
            let resource_id = pick_str_non_empty(&[input, args], &["resource_id", "id"])
                .ok_or(("invalid_argument", "missing 'resource_id'".into()))?;
            let record = store.conversation_resource(owner, resource_id).storage_err()?
                .ok_or(("not_found", format!("conversation resource '{resource_id}' not found")))?;
            let mut result = json!({"found": true, "resource_id": resource_id});
            result["resource"] = record;
            Ok(result)
        },
        "list_conversation_resources" => {
            let input = args.get("input").unwrap_or(args);
            let conv_id = crate::conversation_resources::optional_owner(
                pick_val(&[input, args], &["conversation_id", "id"]),
            )?.map(|cid| resolve_canonical_session_id(store, cid));
            let include_content = pick_bool(&[input, args], &["include_content"]).unwrap_or(false);
            let resources = store.conversation_resource_list(conv_id.as_deref(), include_content).storage_err()?;
            let mut result = json!({"conversation_id": conv_id});
            result["resources"] = Value::Array(resources);
            Ok(result)
        },
        "delete_conversation_resource" => {
            let input = args.get("input").unwrap_or(args);
            let raw_conv_id = pick_str_non_empty(&[input, args], &["conversation_id"])
                .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let conv_id = resolve_canonical_session_id(store, raw_conv_id);
            let resource_id = pick_str_non_empty(&[input, args], &["resource_id", "id"])
                .ok_or(("invalid_argument", "missing 'resource_id'".into()))?;
            let deleted = store.with_write_tx(|tx| tx.delete_conversation_resource(&conv_id, resource_id)).storage_err()?;
            Ok(json!({"ok": true, "conversation_id": conv_id, "resource_id": resource_id, "deleted": deleted}))
        },
        "admit_conversation_user_message" => {
            let input = args.get("input").unwrap_or(args);
            let raw_conv_id = pick_str_non_empty(&[input, args], &["conversation_id"])
                .ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let conv_id_owned = resolve_canonical_session_id(store, raw_conv_id);
            let conv_id = conv_id_owned.as_str();
            let message_id = input.str_non_empty(&["message_id", "id"]).map(str::to_owned).unwrap_or_else(new_id);
            let adm_key = format!("msg_admission:{conv_id}:{message_id}");
            if let Some(existing) = store.kv_opt(&adm_key) { return Ok(existing); }
            let ts = input.i64_any(&["created_at_ms"]).unwrap_or_else(now_ms);
            if store.get_session(conv_id).ok().flatten().is_none() {
                store.upsert_session(&Session {
                    id: conv_id.to_string(), title: "New Chat".into(), workspace_root: suite.workspace_root.display().to_string(),
                    model_connection: None, model_id: None, created_at_ms: ts, updated_at_ms: ts,
                }).storage_err()?;
            }
            let ev = store.append_event(
                conv_id,
                "user_message",
                json!({
                    "id": message_id, "message_id": message_id, "role": "user",
                    "content": input.str_or(&["content", "text"], ""),
                    "attachments": input.get("attachments").cloned().unwrap_or_else(|| json!([])),
                    "created_at_ms": ts
                }),
                50_000,
            ).storage_err()?;
            let receipt = json!({
                "ok": true, "admitted": true, "conversation_id": conv_id, "message_id": message_id, "seq": ev.seq, "created_at_ms": ts
            });
            store.set_kv(&adm_key, &receipt).storage_err()?;
            Ok(receipt)
        },
        "begin_queued_user_turn" => {
            let input = args.get("input").unwrap_or(args);
            let raw_conv_id = pick_str_non_empty(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let conv_id_owned = resolve_canonical_session_id(store, raw_conv_id);
            let conv_id = conv_id_owned.as_str();
            let run_id = input.str_non_empty(&["command_id", "run_id"]).map(ToString::to_string).unwrap_or_else(new_id);
            let assistant_message_id = input.str_non_empty(&["assistant_message_id"]).map(ToString::to_string).unwrap_or_else(|| format!("{run_id}:assistant"));
            let core_config = input.get("core_config").cloned().unwrap_or_else(|| json!({}));
            let digest = sha256_hex(canonical_json_value(&core_config).to_string().as_bytes());
            let ts = input.i64_any(&["now_ms"]).unwrap_or_else(now_ms);
            let (profile, rev) = read_permission_state(store, Some(conv_id));
            let host_invocation = core_config.pointer("/turn_identity/host_invocation").cloned().filter(Value::is_object)
                .unwrap_or_else(|| json!({"version": 1, "host_id": "local-host"}));
            let ctx_window = nola_types::resolve_context_window(core_config.pointer("/context_window/context_window_tokens").and_then(Value::as_u64).map(|v| v as usize)) as u64;
            let reserved = core_config.pointer("/context_window/reserved_output_tokens").and_then(Value::as_u64).unwrap_or(16_384);
            let prompt_limit = ctx_window.saturating_sub(reserved).max(4_096);
            let exact_invocation = json!({
                "conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_message_id,
                "invocation_config_digest": digest, "status": "running", "host_invocation": host_invocation,
                "context_budget": {
                    "context_window_tokens": ctx_window, "reserved_output_tokens": reserved,
                    "prompt_token_limit": prompt_limit, "auto_compact_tokens": (prompt_limit * 60) / 100,
                    "compaction_target_tokens": (prompt_limit * 45) / 100, "auto_compact_percent": 60, "compaction_target_percent": 45
                },
                "core_session_id": core_config.get("session_id").cloned().unwrap_or_else(|| json!(conv_id)),
                "checkpoint_revision": 1i64, "checkpoint_event_cursor": 0i64,
                "checkpoint_sha256": sha256_hex(format!("checkpoint:{conv_id}:{run_id}").as_bytes()),
                "remote_tool_plan": Value::Null
            });
            let active = json!({"conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_message_id, "invocation_config_digest": digest, "status": "running", "started_at_ms": ts});
            store.with_write_tx(|tx| {
                if let Some(owner) = input["lease_owner"].as_str() {
                    if tx.get_kv(&format!("current_run:{conv_id}"))?.is_some_and(|v| !v.is_null()) {
                        return Err(nola_store::StoreError::Other("conversation_busy".into()));
                    }
                    nola_modules::a2ui::consume_ui_action(tx, &format!("agent_cmd_queue:{conv_id}"), &run_id, None, Some((owner, input["delivery_attempt"].as_i64().unwrap_or(0))))?;
                }
                tx.set_kv(&format!("exact_run_invocation:{conv_id}:{run_id}"), &exact_invocation)?;
                tx.set_kv(&format!("current_run:{conv_id}"), &active)
            }).map_err(|e| match &e {
                nola_store::StoreError::Other(code) if code == "conversation_busy" => ("conversation_busy", code.clone()),
                _ => ("storage_error", e.to_string()),
            })?;
            Ok(json!({
                "conversation_id": conv_id, "run_id": run_id, "assistant_message_id": assistant_message_id, "invocation_config_digest": digest,
                "execution": { "control": {"status": "running", "run_id": run_id, "permission_projection_revision": rev},
                "permissions": {"revision": rev, "permission_profile": profile, "pending": load_pending_permission_requests(store, Some(conv_id)), "grants": load_durable_permission_grants(store, Some(conv_id))}
                }
            }))
        },
        "validate_mobile_run_recovery_authority" | "validate_run_recovery_authority" => {
            let input = args.get("input").unwrap_or(args);
            let raw_conv_id = pick_str_non_empty(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let conv_id_owned = resolve_canonical_session_id(store, raw_conv_id);
            let conv_id = conv_id_owned.as_str();
            let expected_run_id = pick_str_non_empty(&[input, args], &["expected_run_id", "run_id"]).ok_or(("invalid_argument", "missing 'expected_run_id'".into()))?;
            let expected_assistant = pick_str_non_empty(&[input, args], &["assistant_message_id"]).ok_or(("invalid_argument", "missing 'assistant_message_id'".into()))?;
            let expected_digest = pick_str_non_empty(&[input, args], &["expected_invocation_config_digest", "invocation_config_digest"]).ok_or(("invalid_argument", "missing 'expected_invocation_config_digest'".into()))?;
            let inv = store.get_kv(&format!("exact_run_invocation:{conv_id}:{expected_run_id}")).storage_err()?
                .ok_or(("not_found", format!("exact run invocation '{expected_run_id}' not found")))?;
            if inv.str_any(&["assistant_message_id"]) != Some(expected_assistant) || inv.str_any(&["invocation_config_digest"]) != Some(expected_digest) {
                return Err(("conflict", "recovery authority does not match the admitted Run invocation".into()));
            }
            if let Some(current) = input.get("current") {
                let run = store.get_kv(&format!("committed_run:{expected_run_id}")).storage_err()?.ok_or(("not_found", "missing committed Run".into()))?;
                let config = &run["core_config"];
                if current["host_invocation"] != inv["host_invocation"]
                    || ["host_catalog", "tools", "permission_rules", "context_window"].iter().any(|k| current.get(*k).is_none() || current[*k] != config[*k])
                { return Err(("conflict", "current authority differs from admitted configuration".into())); }
            }
            Ok(json!({"conversation_id": conv_id, "run_id": expected_run_id, "assistant_message_id": expected_assistant, "invocation_config_digest": expected_digest}))
        },
        "load_exact_run_invocation" => {
            let conv_id = args.req_str_non_empty(&["conversation_id", "conversationID"], "invalid_argument", "missing 'conversation_id'")?;
            let expected_run_id = args.req_str_non_empty(&["expected_run_id", "expectedRunID", "run_id"], "invalid_argument", "missing 'expected_run_id'")?;
            let Some(mut inv) = store.get_kv(&format!("exact_run_invocation:{conv_id}:{expected_run_id}")).storage_err()?.filter(|v| !v.is_null()) else {
                return Ok(Value::Null);
            };
            if let Some(expected_am) = args.str_non_empty(&["assistant_message_id", "assistantMessageID"]) {
                if inv.str_any(&["assistant_message_id"]) != Some(expected_am) { return Ok(Value::Null); }
            }
            if let Some(obj) = inv.as_object_mut() {
                obj.entry("remote_tool_plan").or_insert(Value::Null);
                if let Some(hi) = obj.get_mut("host_invocation").and_then(Value::as_object_mut) { hi.entry("version").or_insert(json!(1)); }
                else { obj.insert("host_invocation".into(), json!({"version": 1})); }
                for k in ["checkpoint_revision", "checkpoint_event_cursor"] {
                    if let Some(n) = obj.get(k).and_then(Value::as_str).and_then(|s| s.parse::<i64>().ok()) { obj.insert(k.into(), json!(n)); }
                }
                if let Some(cb) = obj.get_mut("context_budget").and_then(Value::as_object_mut) {
                    let win = cb.i64_any(&["context_window_tokens"]).unwrap_or(nola_types::DEFAULT_CONTEXT_WINDOW_TOKENS as i64);
                    let lim = (win - cb.i64_any(&["reserved_output_tokens"]).unwrap_or(4_096)).max(1_024);
                    cb.entry("prompt_token_limit").or_insert(json!(lim));
                    cb.entry("auto_compact_tokens").or_insert(json!((lim * 80) / 100));
                    cb.entry("compaction_target_tokens").or_insert(json!((lim * 50) / 100));
                    cb.entry("auto_compact_percent").or_insert(json!(85));
                    cb.entry("compaction_target_percent").or_insert(json!(50));
                }
            }
            if args["include_recovery_context"] == true {
                let run = store.get_kv(&format!("committed_run:{expected_run_id}")).storage_err()?.ok_or(("not_found", "missing committed Run".into()))?;
                if ["conversation_id", "run_id", "assistant_message_id", "invocation_config_digest"].iter().any(|k| inv[*k].is_null() || run[*k] != inv[*k]) {
                    return Err(("conflict", "committed Run identity changed".into()));
                }
                inv["recovery_context"] = json!({"host_dependencies": run.pointer("/core_config/turn_identity/host_dependencies"), "input_origin": run["input_origin"]});
            }
            Ok(inv)
        },
        "stage_assistant_journal_content" => {
            let input = args.get("input").unwrap_or(args);
            if input.pointer("/record/header").is_some() && input.pointer("/content/content_root").is_some() {
                return run_journal::stage_remote_journal_content(store, input);
            }
            let part_id = input.req_str_non_empty(&["part_id", "partID"], "invalid_argument", "missing 'part_id'")?;
            let record = input.get("record").cloned().unwrap_or_else(|| json!({}));
            let identity = record.ptr_val(&["/header/identity", "/identity"]).cloned().unwrap_or_else(|| {
                json!({
                    "conversation_id": input.str_or(&["conversation_id"], "default"), "run_id": input.str_or(&["run_id"], "default"),
                    "assistant_message_id": input.str_or(&["assistant_message_id"], "default")
                })
            });
            let conv_id = identity.str_or(&["conversation_id"], "default");
            let run_id = identity.str_or(&["run_id"], "default");
            let assistant_id = identity.str_or(&["assistant_message_id"], "default");
            let content_ref = input.get("content").cloned().unwrap_or_else(|| json!({}));
            let is_apple_ref = content_ref.get("content_generation").is_some();
            let content_id = content_ref.str_non_empty(&["field", "content_id", "id"]).unwrap_or(part_id).to_string();
            let content_key = format!("assistant_journal_content:{conv_id}:{run_id}:{part_id}:{content_id}");
            let mut text = if input.bool_any(&["restart"]).unwrap_or(false) {
                String::new()
            } else { store.kv_opt(&content_key).and_then(|v| v.str_any(&["text"]).map(str::to_owned)).unwrap_or_default() };
            if let Some(chunks) = input.arr_any(&["chunks"]) {
                for ch in chunks {
                    if let Some(b64) = ch.str_any(&["data_base64"]) {
                        if let Some(decoded) = decode_std_base64(b64) { text.push_str(&String::from_utf8_lossy(&decoded)); }
                    } else if let Some(piece) = ch.str_any(&["text", "data", "utf8"]) { text.push_str(piece); }
                }
            } else if let Some(raw_text) = input.str_any(&["text"]) { text.push_str(raw_text); }
            let total_bytes = text.len() as u64;
            let digest = sha256_hex(text.as_bytes());
            store.set_kv(&content_key, &json!({
                "content_id": content_id, "part_id": part_id, "text": text,
                "total_utf8_bytes": total_bytes, "sha256": digest, "updated_at_ms": now_ms()
            })).storage_err()?;

            let part_key = format!("{conv_id}:{run_id}:{assistant_id}:{part_id}");
            let next_rev = store.get_module_record::<Value>("assistant_journal_part", &part_key).ok().flatten()
                .and_then(|p| p.get("revision").and_then(parse_u64_flex)).unwrap_or(0)
                + 1;
            let body_ref = if is_apple_ref {
                json!({
                    "field": content_id, "content_generation": content_ref.str_or(&["content_generation"], "1"),
                    "utf8_bytes": total_bytes.to_string(),
                    "chunk_count": content_ref.str_or(&["chunk_count"], if total_bytes > 0 { "1" } else { "0" }),
                    "content_root": content_ref.str_or(&["content_root"], &digest), "content_id": content_id, "part_id": part_id,
                    "total_utf8_bytes": total_bytes.to_string(), "sha256": digest, "staged": true
                })
            } else {
                json!({
                    "content_id": content_id, "part_id": part_id,
                    "total_utf8_bytes": total_bytes.to_string(), "utf8_bytes": total_bytes, "sha256": digest, "staged": true
                })
            };
            let part_rec = json!({
                "identity": identity, "part_id": part_id, "generation": "1",
                "revision": next_rev.to_string(), "metadata_revision": next_rev.to_string(), "order_key": {"section": "body", "position": "0"},
                "metadata": record.ptr_val(&["/batch/head/metadata", "/metadata"]).cloned().unwrap_or_else(|| json!({"kind": "text"})),
                "bodies": [body_ref]
            });
            store.put_module_record("assistant_journal_part", &part_key, &part_rec).storage_err()?;
            Ok(body_ref)
        },
        "read_assistant_journal_parts" => {
            let snapshot = args.get("snapshot").cloned().unwrap_or_else(|| json!({}));
            let at = snapshot.get("at").or_else(|| args.get("at")).cloned().unwrap_or_else(|| json!({"revision": "1"}));
            let identity = snapshot.get("identity").or_else(|| at.get("identity")).or_else(|| args.get("identity"));
            let conv_filter = identity.and_then(|i| i.str_any(&["conversation_id"])).or_else(|| args.str_any(&["conversation_id"]));
            let run_filter = identity.and_then(|i| i.str_any(&["run_id"])).or_else(|| args.str_any(&["run_id"]));
            let assistant_filter = identity.and_then(|i| i.str_any(&["assistant_message_id"])).or_else(|| args.str_any(&["assistant_message_id"]));
            let after_part_id = args.str_non_empty(&["after_part_id", "afterPartID"]);
            let max_records = args.u64_any(&["max_records", "maxRecords"]).unwrap_or(64).clamp(1, 512) as usize;
            let mut parts = load_assistant_journal_parts_by_prefix(store, conv_filter, run_filter, assistant_filter)?;
            let section_rank = |p: &Value| -> usize {
                match p.pointer("/order_key/section").and_then(Value::as_str).unwrap_or("") {
                    "transcript" => 0, "tasks" => 1, "skills" => 2, "model_attempts" => 3, _ => 4,
                }
            };
            let pos_val = |p: &Value| p.pointer("/order_key/position").and_then(parse_u64_flex).unwrap_or(0);
            parts.sort_by(|a, b| {
                section_rank(a).cmp(&section_rank(b)).then_with(|| pos_val(a).cmp(&pos_val(b)))
                    .then_with(|| a.str_or(&["part_id"], "").cmp(b.str_or(&["part_id"], "")))
            });
            let filtered: Vec<Value> = if let Some(after) = after_part_id {
                let start_idx = parts.iter().position(|p| p.str_any(&["part_id"]) == Some(after)).map_or(0, |idx| idx + 1);
                parts.into_iter().skip(start_idx).collect()
            } else { parts };
            let has_more = filtered.len() > max_records;
            let page: Vec<Value> = filtered.into_iter().take(max_records).collect();
            let next_part_id = has_more.then(|| page.last().and_then(|p| p.str_any(&["part_id"])).map(ToString::to_string)).flatten();
            Ok(json!({ "at": at, "parts": page, "next_part_id": next_part_id }))
        },
        "read_assistant_journal_part_changes" => {
            let snapshot = args.get("snapshot").cloned().unwrap_or_else(|| json!({}));
            let at = snapshot.get("at").or_else(|| args.get("at")).cloned().unwrap_or_else(|| json!({"revision": "1"}));
            let base = args.get("base").cloned().unwrap_or_else(|| json!({"revision": "0"}));
            let base_rev = base.val_any(&["revision", "sequence"]).and_then(parse_u64_flex).unwrap_or(0);
            let identity = snapshot.get("identity").or_else(|| at.get("identity")).or_else(|| args.get("identity"));
            let conv_filter = identity.and_then(|i| i.str_any(&["conversation_id"])).or_else(|| args.str_any(&["conversation_id"]));
            let run_filter = identity.and_then(|i| i.str_any(&["run_id"])).or_else(|| args.str_any(&["run_id"]));
            let after_part_id = args.str_non_empty(&["after_part_id", "afterPartID"]);
            let max_records = args.u64_any(&["max_records", "maxRecords"]).unwrap_or(64).clamp(1, 512) as usize;
            let mut parts: Vec<Value> = load_assistant_journal_parts_by_prefix(store, conv_filter, run_filter, None)?.into_iter()
                .filter(|p| p.get("revision").and_then(parse_u64_flex).unwrap_or(0) > base_rev).collect();
            parts.sort_by(|a, b| a.str_or(&["part_id"], "").cmp(b.str_or(&["part_id"], "")));
            let filtered: Vec<Value> = parts.into_iter()
                .filter(|p| after_part_id.is_none_or(|after| p.str_or(&["part_id"], "") > after)).collect();
            let has_more = filtered.len() > max_records;
            let changes: Vec<Value> = filtered.into_iter().take(max_records)
                .map(|p| json!({"part_id": p.str_or(&["part_id"], ""), "head": p})).collect();
            let next_part_id = has_more.then(|| changes.last().and_then(|c| c.str_any(&["part_id"])).map(ToString::to_string)).flatten();
            Ok(json!({ "base": base, "at": at, "changes": changes, "next_part_id": next_part_id }))
        },
        "read_assistant_journal_range" => {
            let snapshot = args.get("snapshot").cloned().unwrap_or_else(|| json!({}));
            let identity = snapshot.get("identity").or_else(|| snapshot.pointer("/at/identity")).or_else(|| args.get("identity"));
            let conv_id = identity.and_then(|i| i.str_any(&["conversation_id"])).or_else(|| args.str_any(&["conversation_id"])).unwrap_or("default");
            let run_id = identity.and_then(|i| i.str_any(&["run_id"])).or_else(|| args.str_any(&["run_id"])).unwrap_or("default");
            let part_id = args.req_str_non_empty(&["part_id", "partID"], "invalid_argument", "missing 'part_id'")?;
            let content_id = args.pointer("/content/field").or_else(|| args.pointer("/content/content_id"))
                .or_else(|| args.pointer("/content/id")).or_else(|| args.get("content_id")).and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty()).unwrap_or(part_id);
            let offset_bytes = args.val_any(&["offset_bytes", "offsetBytes"]).and_then(parse_u64_flex).unwrap_or(0) as usize;
            let limit_bytes = args.u64_any(&["limit_bytes", "limitBytes"]).unwrap_or(32_768).clamp(1, 262_144) as usize;
            let expected_bytes = args.pointer("/content/utf8_bytes").and_then(parse_u64_flex).map(|n| n as usize);
            let content_root = args.pointer("/content/content_root").and_then(Value::as_str).filter(|s| !s.trim().is_empty());
            let content_key = format!("assistant_journal_content:{conv_id}:{run_id}:{part_id}:{content_id}");
            let read_text = |key: &str| { store.get_kv(key).ok().flatten().and_then(|v| v.str_any(&["text"]).map(ToString::to_string)) };
            let (mut full_text, from_root) = match content_root.and_then(|root| {
                read_text(&format!("assistant_journal_content_by_root:{conv_id}:{run_id}:{part_id}:{content_id}:{root}"))
            }) {
                Some(t) => (t, true),
                None => (read_text(&content_key).unwrap_or_default(), false),
            };
            if !from_root {
                if let Some(cap) = expected_bytes.filter(|&c| c < full_text.len()) {
                    let (_, cut, _) = slice_utf8_byte_range(&full_text, 0, cap, false, false);
                    full_text.truncate(cut);
                }
            }
            let total = full_text.len();
            let (start, end, slice) = slice_utf8_byte_range(&full_text, offset_bytes, limit_bytes, true, false);
            Ok(json!({
                "offset_bytes": start.to_string(), "next_offset_bytes": end.to_string(), "total_utf8_bytes": total.to_string(),
                "text": slice, "end_of_content": end >= total
            }))
        },
        "backup" => {
            let dest = args.req_str(&["destination"], "invalid_argument", "missing 'destination'")?;
            store.backup_to(Path::new(dest)).storage_err()?;
            Ok(json!({"backup": dest}))
        },
        "capture_mobile_delegation_configuration" => {
            let mut config = args.get("config").cloned().unwrap_or_else(|| json!({}));
            let settings = args.get("settings").cloned().unwrap_or_else(|| json!({}));
            let session_id = pick_str_non_empty(&[&config, args], &["session_id", "conversation_id"]).unwrap_or("default").to_string();
            if let Some(cfg_obj) = config.as_object_mut() {
                cfg_obj.entry("session_id".to_string()).or_insert_with(|| json!(session_id));
                let identity = cfg_obj.entry("turn_identity".to_string()).or_insert_with(|| json!({}));
                if !identity.is_object() { *identity = json!({}); }
                if let Some(id_obj) = identity.as_object_mut() { id_obj.insert("delegation".into(), settings); }
            }
            store.set_kv(&format!("mobile_delegation_cfg:{session_id}"), &config).storage_err()?;
            let _ = store.set_kv("mobile_delegation_cfg:latest", &config);
            Ok(config)
        },
        "prepare_mobile_delegated_task" => {
            let (input, req, payload, tool_input) = unpack_mobile_task_args(args);
            let now = input.i64_any(&["now_ms"]).unwrap_or_else(now_ms);
            let parent_session_id = pick_str_non_empty(&[req, input, args], &["conversation_id", "session_id", "parent_conversation_id"])
                .unwrap_or("default").to_string();
            let call_id = pick_str(&[payload, req, input], &["call_id", "effect_id"]).unwrap_or("").to_string();

            let existing = (!call_id.is_empty()).then(|| {
                suite.list_records::<Value>("mobile_delegated_task").ok().and_then(|list| {
                    list.into_iter().find(|r| r.ptr_str(&["/task/owner_session_id"]) == Some(parent_session_id.as_str())
                        && r.ptr_str(&["/task/call_id"]) == Some(call_id.as_str()))
                })
            }).flatten();

            let (task_id, task_obj, replayed) = if let Some(prev) = existing {
                let tid = prev.ptr_str(&["/task/id", "/id"]).unwrap_or("").to_string();
                let task = prev.get("task").cloned().unwrap_or(prev);
                (tid, task, true)
            } else {
                let tid = pick_str_non_empty(&[tool_input, input], &["task_id"]).map(ToString::to_string).unwrap_or_else(new_id);
                let child_session_id = tool_input.str_non_empty(&["child_session_id"]).map(ToString::to_string).unwrap_or_else(|| format!("child-{tid}"));
                let prompt = tool_input.str_or(&["prompt", "task", "instruction", "message", "description"], "").to_string();
                let requested_expert = tool_input.str_any(&["expert", "expert_id", "expert_name", "agent", "role"])
                    .map(|s| s.trim().trim_start_matches('@')).filter(|s| !s.is_empty());
                let matched_expert: Option<Value> = requested_expert.and_then(|target| {
                    suite.list_records::<Value>("expert_peer").ok()?.into_iter().find(|exp| {
                        let avail = exp.str_or(&["availability"], "active");
                        let callable = exp.ptr_bool(&["/defaults/subagentCallable", "/subagent_callable"]).unwrap_or(true);
                        !avail.eq_ignore_ascii_case("disabled") && !avail.eq_ignore_ascii_case("archived") && callable
                            && (exp.str_or(&["id"], "") == target || exp.str_or(&["name"], "").eq_ignore_ascii_case(target))
                    })
                });
                if payload["capability_id"] == "delegate_expert" && matched_expert.is_none() {
                    return Err(("expert_unavailable", "Select an active, subagent-callable expert by name or ID.".into()));
                }
                let title = tool_input.str_non_empty(&["title", "name"])
                    .or_else(|| matched_expert.as_ref().and_then(|e| e.str_non_empty(&["name"])))
                    .or_else(|| tool_input.str_non_empty(&["agent"])).unwrap_or("Delegated Task").to_string();

                let mut child_config = store.kv_opt(&format!("mobile_delegation_cfg:{parent_session_id}")).filter(|v| v.is_object())
                    .or_else(|| store.kv_opt("mobile_delegation_cfg:latest").filter(|v| v.is_object()))
                    .unwrap_or_else(default_mobile_child_config);
                let (mut expert_id_val, mut expert_name_val) = (None, None);
                if let Some(exp) = matched_expert.as_ref() {
                    let (eid, ename) = (exp.str_or(&["id"], "").to_string(), exp.str_or(&["name"], "").to_string());
                    let eprompt = exp.ptr_str_non_empty(&["/system_prompt", "/defaults/systemPrompt", "/description"]).unwrap_or("").to_string();
                    let etools: Vec<String> = exp.arr_any(&["allowed_tools"]).filter(|a| !a.is_empty())
                        .or_else(|| exp.pointer("/defaults/allowedTools").and_then(Value::as_array))
                        .map(|arr| arr.iter().filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string)).collect())
                        .unwrap_or_default();
                    let emodel = exp.ptr_str_non_empty(&["/model_override", "/defaults/modelSelectionID"]).map(ToString::to_string);
                    if !eprompt.is_empty() {
                        let _ = store.set_kv(&format!("child_instructions:{child_session_id}"), &json!({"expert_id": eid, "expert_name": ename, "system_prompt": eprompt}));
                    }
                    if let Some(cfg_obj) = child_config.as_object_mut() {
                        cfg_obj.insert("expert_id".into(), json!(eid));
                        cfg_obj.insert("expert_name".into(), json!(ename));
                        if !eprompt.is_empty() { cfg_obj.insert("expert_system_prompt".into(), json!(eprompt)); }
                        if let Some(m) = emodel { cfg_obj.insert("model_override".into(), json!(m)); }
                        if !etools.is_empty() {
                            cfg_obj.insert("allowed_tools".into(), json!(etools));
                            if let Some(existing_tools) = cfg_obj.arr_any(&["tools"]).cloned() {
                                let filtered = existing_tools.into_iter().filter(|t| {
                                    let tname = t.ptr_str(&["/function/name", "/name"]).unwrap_or("");
                                    etools.iter().any(|allowed| allowed == tname)
                                }).collect();
                                cfg_obj.insert("tools".into(), Value::Array(filtered));
                            }
                        }
                    }
                    expert_id_val = Some(eid);
                    expert_name_val = Some(ename);
                }
                if let Some(cfg_obj) = child_config.as_object_mut() { cfg_obj.insert("session_id".into(), json!(child_session_id)); }

                conversation_access::bind_child(store, &child_session_id, &parent_session_id)?;
                let _ = store.upsert_session(&Session {
                    id: child_session_id.clone(), title: title.clone(), workspace_root: suite.workspace_root.display().to_string(),
                    model_connection: None, model_id: None, created_at_ms: now, updated_at_ms: now,
                });
                let task = json!({
                    "id": tid, "task_id": tid, "kind": "agent", "status": "queued", "title": title, "prompt": prompt,
                    "expert_id": expert_id_val, "expert_name": expert_name_val,
                    "owner_session_id": parent_session_id, "parent_conversation_id": parent_session_id,
                    "parent_run_id": req.get("run_id").or_else(|| input.get("parent_run_id")).or_else(|| child_config.pointer("/turn_identity/run_id")),
                    "conversation_id": parent_session_id, "child_session_id": child_session_id, "child_conversation_id": child_session_id,
                    "run_id": format!("run-{tid}"), "assistant_message_id": format!("{tid}:assistant"),
                    "call_id": call_id, "attempt": 0, "guidance": [], "created_at_ms": now, "updated_at_ms": now
                });
                let stored = json!({"id": tid, "task_id": tid, "task": task, "child_config": child_config, "updated_at_ms": now});
                suite.upsert_record("mobile_delegated_task", &tid, &stored).storage_err()?;
                let _ = suite.upsert_record("runtime_task", &tid, &task);
                let _ = store.set_kv(&format!("mobile_task_child_cfg:{tid}"), &child_config);
                (tid, task, false)
            };
            let child_sid = task_obj.str_or(&["child_session_id"], "");
            let status = task_obj.str_or(&["status"], "queued");
            Ok(json!({
                "ok": true, "prepared": {"task": task_obj, "replayed": replayed, "source_admitted": false}, "response": {
                "type": "task_promoted", "call_id": call_id, "task_id": task_id, "child_session_id": child_sid, "status": status,
                "output": {"task_id": task_id, "child_session_id": child_sid, "status": status, "replayed": replayed} }
            }))
        },
        "prepare_mobile_task_guidance" => {
            let (input, req, payload, tool_input) = unpack_mobile_task_args(args);
            let now = input.i64_any(&["now_ms"]).unwrap_or_else(now_ms);
            let task_id = pick_str_non_empty(&[tool_input, input, args], &["task_id", "id"])
                .ok_or(("invalid_argument", "missing 'task_id'".into()))?;
            let call_id = pick_str(&[payload, req], &["call_id", "effect_id"]).unwrap_or("");
            let guidance = tool_input.val_any(&["message", "guidance", "content", "text"]).cloned().unwrap_or_else(|| json!(""));
            let receipt_id = new_id();
            let entry = json!({"receipt_id": receipt_id, "task_id": task_id, "guidance": guidance, "status": "accepted", "created_at_ms": now});
            if let Ok(Some(mut rec)) = suite.get_record::<Value>("mobile_delegated_task", task_id) {
                if let Some(task_obj) = rec.get_mut("task").and_then(Value::as_object_mut) {
                    if let Some(arr) = task_obj.entry("guidance".to_string()).or_insert_with(|| json!([])).as_array_mut() {
                        arr.push(entry.clone());
                    }
                    task_obj.insert("updated_at_ms".into(), json!(now));
                }
                if let Some(obj) = rec.as_object_mut() { obj.insert("updated_at_ms".into(), json!(now)); }
                let _ = suite.upsert_record("mobile_delegated_task", task_id, &rec);
                if let Some(task_val) = rec.get("task") { let _ = suite.upsert_record("runtime_task", task_id, task_val); }
            }
            let _ = store.set_kv(&format!("task_guidance_receipt:{receipt_id}"), &entry);
            let _ = store.set_kv(&format!("task_guidance_receipt:{task_id}"), &entry);
            Ok(json!({
                "ok": true, "type": "tool_completed", "call_id": call_id, "outcome": "succeeded",
                "task_id": task_id, "receipt_id": receipt_id, "accepted": true,
                "output": {"execution": {"state": "completed"}, "result": entry}, "full_output_ref": Value::Null, "artifacts": []
            }))
        },
        "observe_mobile_task" => {
            let (input, req, payload, tool_input) = unpack_mobile_task_args(args);
            let task_id = pick_str_non_empty(&[tool_input, input, args], &["task_id", "id"])
                .ok_or(("invalid_argument", "missing 'task_id'".into()))?;
            let call_id = pick_str(&[payload, req], &["call_id", "effect_id"]).unwrap_or("");
            let capability = payload.str_or(&["capability_id", "tool"], "read_task");
            let task_val = suite.get_record::<Value>("mobile_delegated_task", task_id).storage_err()?
                .and_then(|r| r.get("task").cloned()).or_else(|| suite.get_record::<Value>("runtime_task", task_id).ok().flatten());
            let status = task_val.as_ref().and_then(|t| t.str_any(&["status"])).unwrap_or("not_found").to_string();
            let is_terminal = matches!(status.as_str(), "completed" | "failed" | "cancelled" | "not_found");
            let wait_ms = if capability == "wait_task" && !is_terminal {
                tool_input.i64_any(&["wait_ms", "timeout_ms"]).unwrap_or(5_000).clamp(0, 300_000)
            } else { 0 };
            let latest_output = task_val.as_ref().and_then(|t| t.val_any(&["result", "output"]).cloned()).filter(|v| !v.is_null()).or_else(|| {
                    let child_sid = task_val.as_ref()?.str_any(&["child_session_id"])?;
                    crate::web_api::reconstruct_v2_messages(store, child_sid).0.into_iter().rev()
                        .find(|m| m.str_any(&["role"]) == Some("assistant")).and_then(|m| m.get("content").cloned())
                }).unwrap_or(Value::Null);
            let outcome = if matches!(status.as_str(), "failed" | "not_found") { "failed" } else { "succeeded" };
            let task_json = task_val.unwrap_or(Value::Null);
            Ok(json!({
                "task_id": task_id, "status": status, "terminal": is_terminal, "wait_ms": wait_ms, "task": task_json, "response": {
                "type": "tool_completed", "call_id": call_id, "outcome": outcome, "output": {
                "execution": {"state": if is_terminal { "completed" } else { "running" }},
                "task_id": task_id, "status": status, "terminal": is_terminal, "task": task_json, "result": latest_output },
                "full_output_ref": Value::Null, "artifacts": [] }
            }))
        },
        "load_mobile_task_child_configuration" => {
            let input = args.get("input").unwrap_or(args);
            let task_id = pick_str_non_empty(&[input, args], &["task_id", "id"]).ok_or(("invalid_argument", "missing 'task_id'".into()))?;
            if let Some(cfg) = store.kv_opt(&format!("mobile_task_child_cfg:{task_id}")).filter(|v| v.is_object()) { return Ok(cfg); }
            if let Ok(Some(rec)) = suite.get_record::<Value>("mobile_delegated_task", task_id) {
                if let Some(cfg) = rec.get("child_config").filter(|v| v.is_object()) { return Ok(cfg.clone()); }
                let owner_sid = rec.ptr_str(&["/task/owner_session_id"]).unwrap_or("default");
                let child_sid = rec.ptr_str(&["/task/child_session_id"]).unwrap_or(task_id);
                let mut cfg = store.kv_opt(&format!("mobile_delegation_cfg:{owner_sid}")).filter(|v| v.is_object())
                    .unwrap_or_else(default_mobile_child_config);
                if let Some(obj) = cfg.as_object_mut() { obj.insert("session_id".into(), json!(child_sid)); }
                return Ok(cfg);
            }
            Err(("not_found", format!("mobile delegated task configuration '{task_id}' not found")))
        },
        "admit_mobile_task_child" => {
            let input = args.get("input").unwrap_or(args);
            let task_id = pick_str_non_empty(&[input, args], &["task_id", "id"]).ok_or(("invalid_argument", "missing 'task_id'".into()))?;
            let now = input.i64_any(&["now_ms"]).unwrap_or_else(now_ms);
            let lease_until_ms = input.i64_any(&["lease_until_ms"]).unwrap_or(now + 60_000);
            let worker = input.get("worker").cloned().unwrap_or_else(|| json!({}));
            let candidate_cfg = input.get("candidate_config");
            let Some(mut rec) = suite.get_record::<Value>("mobile_delegated_task", task_id).storage_err()? else { return Ok(Value::Null); };
            let current_status = rec.ptr_str(&["/task/status"]).unwrap_or("queued").to_string();
            let active_lease = rec.pointer("/lease/lease_until_ms").and_then(Value::as_i64).unwrap_or(0);
            if matches!(current_status.as_str(), "completed" | "failed")
                || (current_status == "running" && active_lease > now && rec.pointer("/lease/worker").is_some_and(|w| w != &worker))
            { return Ok(Value::Null); }
            let cancellation_only = current_status == "cancelled";
            let attempt = rec.ptr_u64(&["/task/attempt"]).unwrap_or(0) + 1;
            let parent_conv_id = rec.ptr_str(&["/task/owner_session_id", "/task/parent_conversation_id"])
                .ok_or(("invalid_state", "Delegated task has no owner".into()))?.to_owned();
            if input["parent_conversation_id"].as_str().is_some_and(|p| !p.is_empty() && p != parent_conv_id) {
                return Err(("invalid_argument", "Delegated task belongs to another parent".into()));
            }
            let child_conv_id = rec.ptr_str(&["/task/child_session_id"]).map(ToString::to_string).unwrap_or_else(|| format!("child-{task_id}"));
            conversation_access::bind_child(store, &child_conv_id, &parent_conv_id)?;
            let core_session_id = candidate_cfg.and_then(|c| c.str_non_empty(&["session_id"])).map(ToString::to_string).unwrap_or_else(|| child_conv_id.clone());
            let run_id = rec.ptr_str(&["/task/run_id"]).map(ToString::to_string).unwrap_or_else(|| format!("run-{task_id}"));
            let assistant_message_id = rec.ptr_str(&["/task/assistant_message_id"]).map(ToString::to_string).unwrap_or_else(|| format!("{task_id}:assistant"));
            let expert_target = rec.pointer("/task/expert_target").cloned().unwrap_or(Value::Null);
            let lease_info = json!({"attempt": attempt, "worker": worker, "lease_until_ms": lease_until_ms, "admitted_at_ms": now});
            if let Some(task_obj) = rec.get_mut("task").and_then(Value::as_object_mut) {
                if !cancellation_only { task_obj.insert("status".into(), json!("running")); }
                task_obj.insert("attempt".into(), json!(attempt));
                task_obj.insert("updated_at_ms".into(), json!(now));
            }
            if let Some(obj) = rec.as_object_mut() {
                obj.insert("lease".into(), lease_info.clone());
                obj.insert("updated_at_ms".into(), json!(now));
                if let Some(cfg) = candidate_cfg.filter(|v| v.is_object()) { obj.insert("child_config".into(), cfg.clone()); }
            }
            suite.upsert_record("mobile_delegated_task", task_id, &rec).storage_err()?;
            if let Some(task_val) = rec.get("task") { let _ = suite.upsert_record("runtime_task", task_id, task_val); }
            Ok(json!({
                "task_id": task_id, "parent_conversation_id": parent_conv_id, "attempt": attempt,
                "current": lease_info, "cancellation_only": cancellation_only,
                "invocation": {"conversation_id": child_conv_id, "run_id": run_id, "core_session_id": core_session_id, "assistant_message_id": assistant_message_id},
                "expert_target": expert_target
            }))
        },
        "load_task_child_conversation_window" => {
            let dest = args.get("destination").unwrap_or(args);
            let child_conv_id = pick_str_non_empty(&[dest, args], &["child_conversation_id", "childConversationID", "conversation_id"])
                .ok_or(("invalid_argument", "missing 'child_conversation_id'".into()))?;
            let limit = args.u64_any(&["limit"]).map(|n| n.clamp(1, 500) as usize);
            let effective_before = args.i64_any(&["before_ordinal", "beforeOrdinal"]).or_else(|| limit.map(|_| i64::MAX));
            let sess = get_session_case_insensitive(store, child_conv_id).storage_err()?.unwrap_or_else(|| Session {
                id: child_conv_id.to_string(), title: "Task Child".into(), workspace_root: String::new(),
                model_connection: None, model_id: None, created_at_ms: now_ms(), updated_at_ms: now_ms(),
            });
            let mut resp = build_conversation_projection_response(store, &sess, 0, limit, effective_before, true);
            let ownership = json!({
                "kind": "task_child", "task_id": dest.val_any(&["task_id", "taskID"]).cloned().unwrap_or(Value::Null),
                "parent_conversation_id": dest.val_any(&["parent_conversation_id", "parentConversationID"]).cloned().unwrap_or(Value::Null),
                "parent_run_id": dest.val_any(&["parent_run_id", "parentRunID"]).cloned().unwrap_or(Value::Null),
                "child_conversation_id": child_conv_id,
                "child_run_id": dest.val_any(&["child_run_id", "childRunID"]).cloned().unwrap_or(Value::Null)
            });
            if let Some(proj) = resp.get_mut("projection").and_then(Value::as_object_mut) {
                proj.insert("execution_ownership".into(), ownership.clone());
            }
            if let Some(obj) = resp.as_object_mut() {
                obj.entry("assistant_journal_heads".to_string()).or_insert_with(|| json!([]));
                obj.insert("execution_ownership".into(), ownership);
            }
            Ok(resp)
        },
        "load_exact_run_trace_replay" => {
            let conv_id = args.req_str_non_empty(&["conversation_id"], "invalid_argument", "missing 'conversation_id'")?;
            let run_id = args.req_str_non_empty(&["run_id"], "invalid_argument", "missing 'run_id'")?;
            let assistant_msg_id = args.str_or(&["assistant_message_id"], "");
            let after_seq = args.i64_any(&["after_sequence"]).unwrap_or(0).max(0);
            let limit = args.u64_any(&["limit"]).unwrap_or(256).clamp(1, 256) as usize;
            let matching: Vec<Value> = store.kv_arr(&format!("run_trace:{conv_id}:{run_id}")).into_iter()
                .filter(|ev| assistant_msg_id.is_empty() || ev.str_any(&["message_id", "messageId"]).is_none_or(|m| m == assistant_msg_id))
                .collect();
            let max_seq = matching.iter().filter_map(|e| e.i64_any(&["sequence"])).max().unwrap_or(0);
            let frontier = args.i64_any(&["through_sequence"]).map(|t| t.max(after_seq)).unwrap_or_else(|| max_seq.max(after_seq));
            let (mut page_events, mut cursor) = (Vec::new(), after_seq);
            for ev in matching {
                let seq = ev.i64_any(&["sequence"]).unwrap_or(0);
                if seq == cursor + 1 && seq <= frontier && page_events.len() < limit {
                    page_events.push(ev);
                    cursor += 1;
                }
            }
            let effective_trace_id = page_events.first().and_then(|e| e.str_any(&["trace_id", "traceId"]))
                .map(ToString::to_string).unwrap_or_else(|| format!("trace-{run_id}"));
            Ok(json!({"trace_id": effective_trace_id, "through_sequence": frontier, "next_sequence": cursor, "events": page_events}))
        },
        "recover_observed_orphaned_run" => {
            let conv_id = args.req_str_non_empty(&["conversation_id"], "invalid_argument", "missing 'conversation_id'")?;
            let run_id = args.req_str_non_empty(&["expected_run_id", "run_id"], "invalid_argument", "missing 'expected_run_id'")?;
            let interrupted_at_ms = args.i64_any(&["interrupted_at_ms"]).unwrap_or_else(now_ms);
            for run_key in [format!("committed_run:{run_id}"), format!("active_run:{conv_id}:{run_id}")] {
                if let Some(mut run) = store.kv_opt(&run_key) {
                    if let Some(obj) = run.as_object_mut() {
                        obj.insert("turn_status".into(), json!("cancelled"));
                        obj.insert("orphaned_recovered".into(), json!(true));
                        obj.insert("interrupted_at_ms".into(), json!(interrupted_at_ms));
                        if let Some(p) = obj.get_mut("pending_permissions").and_then(Value::as_array_mut) { p.clear(); }
                    }
                    let _ = store.set_kv(&run_key, &run);
                }
            }
            let _ = store.set_kv(&format!("open_waits:{conv_id}"), &json!([]));
            let _ = store.set_kv(&format!("orphaned_run_recovery:{conv_id}:{run_id}"), &json!({
                "conversation_id": conv_id, "run_id": run_id, "status": "interrupted", "interrupted_at_ms": interrupted_at_ms,
                "interrupted_at": args.get("interrupted_at").cloned().unwrap_or(Value::Null),
                "observed_deliveries": args.get("observed_deliveries").cloned().unwrap_or_else(|| json!([]))
            }));
            Ok(json!({"ok": true, "recovered": true, "conversation_id": conv_id, "run_id": run_id, "status": "interrupted", "interrupted_at_ms": interrupted_at_ms}))
        },
        "query_claimable_memory_jobs" => {
            let input = args.get("input").unwrap_or(args);
            let conv_id = pick_str_non_empty(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let now_epoch_ms = i64_loose(input.get("now_epoch_ms").or_else(|| args.get("now_epoch_ms"))).unwrap_or_else(now_ms);
            let claimable: Vec<Value> = store.kv_arr(&format!("memory_jobs:{conv_id}")).into_iter().filter(|j| {
                match j.str_or(&["status"], "pending") {
                    "pending" | "queued" => true,
                    "retry_scheduled" => j.i64_any(&["next_retry_at_ms"]).is_none_or(|t| t <= now_epoch_ms),
                    "claimed" => j.i64_any(&["lease_until_epoch_ms"]).is_some_and(|t| t <= now_epoch_ms),
                    _ => false,
                }
            }).collect();
            Ok(Value::Array(claimable))
        },
        "build_memory_worker_plan" => {
            let input = args.get("input").unwrap_or(args);
            let conv_id = pick_str_non_empty(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let job_id = pick_str_non_empty(&[input, args], &["job_id"]).ok_or(("invalid_argument", "missing 'job_id'".into()))?;
            let (messages, events) = crate::web_api::reconstruct_v2_messages(store, conv_id);
            let last_seq = events.last().and_then(|e| e.i64_any(&["seq"])).unwrap_or(0);
            let existing_memories: Vec<_> = nola_modules::memory::public_recall(store, "", None, 50)
                .storage_err()?.iter().map(|m| crate::memory_control::memory_record(&m.item, Some(m))).collect();
            Ok(json!({
                "job_id": job_id, "conversation_id": conv_id, "input_watermark": format!("seq:{last_seq}"),
                "messages": messages, "existing_memories": existing_memories,
                "instructions": "Extract durable user preferences, facts, and project context."
            }))
        },
        "reduce_and_commit_idle_submission" => {
            let input = args.get("input").unwrap_or(args);
            let conv_id = pick_str_non_empty(&[input, args], &["conversation_id"]).ok_or(("invalid_argument", "missing 'conversation_id'".into()))?;
            let submission = input.get("submission").or_else(|| args.get("submission")).ok_or(("invalid_argument", "missing 'submission'".into()))?;
            let sub_type = submission.str_or(&["type"], "");
            let job_id = submission.str_or(&["job_id"], "");
            let committed_at_ms = i64_loose(input.get("committed_at_ms").or_else(|| submission.get("now_epoch_ms"))).unwrap_or_else(now_ms);
            let jobs_key = format!("memory_jobs:{conv_id}");
            let mut jobs = store.kv_arr(&jobs_key);
            let mut updated_status = "committed".to_string();
            match sub_type {
                "claim_memory_worker" => {
                    let (worker_id, token) = (submission.str_or(&["worker_id"], ""), submission.str_or(&["ownership_token"], ""));
                    let lease_until = i64_loose(submission.get("lease_until_epoch_ms")).unwrap_or(committed_at_ms + 15 * 60 * 1_000);
                    if let Some(job) = jobs.iter_mut().find(|j| j.str_any(&["id"]) == Some(job_id)) {
                        job["status"] = json!("claimed");
                        job["worker_id"] = json!(worker_id);
                        job["ownership_token"] = json!(token);
                        job["claimed_at_ms"] = json!(committed_at_ms);
                        job["lease_until_epoch_ms"] = json!(lease_until);
                    } else if !job_id.is_empty() {
                        jobs.push(json!({"id": job_id, "conversation_id": conv_id, "status": "claimed", "worker_id": worker_id,
                            "ownership_token": token, "claimed_at_ms": committed_at_ms, "lease_until_epoch_ms": lease_until}));
                    }
                    updated_status = "claimed".to_string();
                }
                "heartbeat_memory_worker" => {
                    let token = submission.str_or(&["ownership_token"], "");
                    let lease_until = i64_loose(submission.get("lease_until_epoch_ms")).unwrap_or(committed_at_ms + 15 * 60 * 1_000);
                    if let Some(job) = jobs.iter_mut().find(|j| j.str_any(&["id"]) == Some(job_id)) {
                        if token.is_empty() || job.str_any(&["ownership_token"]) == Some(token) {
                            job["lease_until_epoch_ms"] = json!(lease_until);
                            job["last_heartbeat_ms"] = json!(committed_at_ms);
                        }
                    }
                    updated_status = "claimed".to_string();
                }
                "memory_worker_completed" => {
                    let watermark = submission.str_or(&["completion_watermark"], "");
                    if let Some(job) = jobs.iter_mut().find(|j| j.str_any(&["id"]) == Some(job_id)) {
                        job["status"] = json!("completed");
                        job["completion_watermark"] = json!(watermark);
                        job["completed_at_ms"] = json!(committed_at_ms);
                    }
                    for raw in submission.get("output").and_then(|o| o.arr_any(&["memories", "items", "records"])).into_iter().flatten() {
                        let content = raw.str_or(&["content"], "").trim();
                        if content.is_empty() { continue; }
                        let kind = raw.str_or(&["kind"], "fact");
                        let _ = store.upsert_memory(&MemoryItem {
                            id: raw.str_non_empty(&["id"]).map(ToString::to_string).unwrap_or_else(new_id),
                            namespace: format!("{}:{kind}", raw.str_or(&["scope"], "global")),
                            title: raw.str_any(&["summary", "title"]).unwrap_or(kind).to_string(), content: content.to_string(),
                            tags: raw.str_vec(&["tags"]), created_at_ms: committed_at_ms, updated_at_ms: committed_at_ms,
                        });
                    }
                    updated_status = "completed".to_string();
                }
                "memory_worker_failed" => {
                    let retry_after = i64_loose(submission.get("retry_after_ms")).unwrap_or(60_000);
                    let max_retries = i64_loose(submission.get("max_retry_count")).unwrap_or(3);
                    let err_msg = submission.str_or(&["error"], "memory worker failed");
                    if let Some(job) = jobs.iter_mut().find(|j| j.str_any(&["id"]) == Some(job_id)) {
                        let retries = job.i64_any(&["retry_count"]).unwrap_or(0) + 1;
                        job["retry_count"] = json!(retries);
                        job["last_error"] = json!(err_msg);
                        if retries >= max_retries {
                            job["status"] = json!("failed");
                            updated_status = "failed".to_string();
                        } else {
                            job["status"] = json!("retry_scheduled");
                            job["next_retry_at_ms"] = json!(committed_at_ms + retry_after);
                            updated_status = "retry_scheduled".to_string();
                        }
                    }
                }
                other => return Err(("unsupported_command", format!("unsupported idle submission type '{other}'"))),
            }
            store.set_kv(&jobs_key, &Value::Array(jobs)).storage_err()?;
            Ok(json!({
                "ok": true, "conversation_id": conv_id, "submission_type": sub_type,
                "job_id": job_id, "status": updated_status, "committed_at_ms": committed_at_ms
            }))
        },
        other => Err(("unsupported_command", format!("unsupported daemon command '{other}'"))),
    }
}

fn resolve_chat_model_from_candidates(store: &Store, args: &Value) -> Value {
    let candidates: Vec<(&str, bool, &str)> = args.arr_any(&["candidates"]).into_iter().flatten()
        .filter_map(|c| Some((c.str_any(&["profile_id"])?, c.bool_any(&["allowed_for_chat"]).unwrap_or(true), c.str_or(&["availability"], "available"))))
        .collect();
    let evaluate_candidate = |profile_id: &str, origin: &str| -> Value {
        let Some(&(_, allowed, avail)) = candidates.iter().find(|&&(id, _, _)| id == profile_id) else {
        return json!({"kind": "unavailable", "profile_id": profile_id, "origin": origin, "reason": "missing"}); }; if !allowed {
        return json!({"kind": "unavailable", "profile_id": profile_id, "origin": origin, "reason": "not_allowed_for_chat"}); } match avail {
        "available" => json!({"kind": "resolved", "profile_id": profile_id, "origin": origin}),
        "disabled" | "not_installed" | "unsupported_runtime" => json!({"kind": "unavailable", "profile_id": profile_id, "origin": origin, "reason": avail}),
        _ => json!({"kind": "invalid_configuration"}), }
    };
    let intent_obj = args.get("intent").and_then(Value::as_object);
    match intent_obj.and_then(|o| o.str_any(&["kind"])).unwrap_or("inherit") {
        "explicit" => match intent_obj.and_then(|o| o.str_non_empty(&["profile_id"])) {
            Some(pid) => evaluate_candidate(pid, "conversation"),
            None => json!({"kind": "invalid_configuration"}),
        },
        "inherit" => {
            let selection = match args.val_any(&["default_value_json", "defaultValueJSON"]) {
                None | Some(Value::Null) => ChatDefaultModelSelection::Automatic,
                Some(Value::String(raw)) => match parse_chat_default_model_config(raw) {
                    Ok(sel) => sel,
                    Err(_) => return json!({"kind": "invalid_configuration"}),
                },
                Some(_) => return json!({"kind": "invalid_configuration"}),
            };
            match selection {
                ChatDefaultModelSelection::Profile(profile_id) => evaluate_candidate(&profile_id, "default"),
                ChatDefaultModelSelection::Automatic => {
                    let mut available = candidates.iter().filter(|&&(_, ok, a)| ok && a == "available").map(|c| c.0);
                    let Some(first) = available.next() else { return json!({"kind": "no_automatic_candidate"}) };
                    let preferred = if candidates.len() == 1 { None }
                        else { crate::conversation_model::automatic_profile(store) };
                    let selected = available.find(|id| Some(*id) == preferred.as_deref()).unwrap_or(first);
                    json!({"kind": "resolved", "profile_id":selected, "origin":"automatic"})
                }
            }
        }
        _ => json!({"kind": "invalid_configuration"}),
    }
}

type ProductSettingEntry = (Value, String, u64, i64);

fn load_product_setting_entry(store: &Store, key: &str) -> Result<Option<ProductSettingEntry>, (&'static str, String)> {
    Ok(nola_store::db::read_setting_record(key, |name| store.get_kv(name)).storage_err()?.and_then(decode_product_setting_entry))
}

fn decode_product_setting_entry(v: Value) -> Option<ProductSettingEntry> {
    if v.bool_any(&["__nola_setting"]) == Some(true) {
        if v.bool_any(&["deleted"]) == Some(true) { return None; }
        let val = v.get("value").cloned().unwrap_or(Value::Null);
        let val_json = v.str_any(&["value_json"]).map(ToString::to_string)
            .unwrap_or_else(|| serde_json::to_string(&val).unwrap_or_else(|_| "null".into()));
        return Some((val, val_json, v.u64_any(&["revision"]).unwrap_or(1), v.i64_any(&["updated_at_ms"]).unwrap_or(0)));
    }
    let val_json = serde_json::to_string(&v).unwrap_or_else(|_| "null".into());
    Some((v, val_json, 1, 0))
}

fn put_product_setting_impl(store: &Store, args: &Value, require_check: bool) -> Result<Value, (&'static str, String)> {
    let input = args.get("input").unwrap_or(args);
    let key = pick_str(&[input, args], &["key"]).ok_or(("invalid_argument", "missing 'key'".into()))?;
    let expected_rev = pick_u64(&[input, args], &["expected_revision"]);
    let (val, val_json_str) = if let Some(vj) = input.get("value_json").or_else(|| args.get("value_json")) {
        if let Some(s) = vj.as_str() {
            (serde_json::from_str::<Value>(s).unwrap_or_else(|_| Value::String(s.to_string())), s.to_string())
        } else { (vj.clone(), serde_json::to_string(vj).unwrap_or_else(|_| "null".into())) }
    } else {
        let v = input.get("value").or_else(|| args.get("value")).cloned().unwrap_or(Value::Null);
        let s = serde_json::to_string(&v).unwrap_or_else(|_| "null".into());
        (v, s)
    };
    if key == "chat.default_model" { parse_chat_default_model_config(&val_json_str).map_err(|msg| ("invalid_argument", msg))?; }
    if key == crate::config::PRODUCT_SETTING_SUBAGENT_ROUTING && !val.is_object() {
        return Err(("invalid_argument", "chat.subagent_routing value must be a JSON object".into()));
    }
    if key == crate::config::PRODUCT_SETTING_IMAGE_MODEL && !matches!(val, Value::Null | Value::String(_) | Value::Object(_)) {
        return Err(("invalid_argument", "chat.default_image_model value must be a string, null, or JSON object".into()));
    }
    if key == crate::config::PRODUCT_SETTING_VIDEO_MODEL && !matches!(val, Value::Null | Value::String(_) | Value::Object(_)) {
        return Err(("invalid_argument", "chat.default_video_model value must be a string, null, or JSON object".into()));
    }
    crate::product_settings::validate(key, &val).map_err(|msg| ("invalid_argument", msg))?;
    let ts = pick_i64(&[input, args], &["updated_at_ms"]).unwrap_or_else(now_ms);
    crate::product_settings::write(store, key, Some((val, val_json_str)), expected_rev, require_check, ts)
}

fn parse_schedule_hour_minute(input: &Value) -> (u32, u32) {
    if let Some((h_s, m_s)) = input.str_any(&["time"]).and_then(|t| t.trim().split_once(':')) {
        if let (Ok(h), Ok(m)) = (h_s.parse::<u32>(), m_s.parse::<u32>()) { return (h.min(23), m.min(59)); }
    }
    (input.u64_any(&["hour"]).map(|n| (n as u32).min(23)).unwrap_or(9), input.u64_any(&["minute"]).map(|n| (n as u32).min(59)).unwrap_or(0))
}

fn parse_schedule_iso_weekday(input: &Value) -> u32 {
    if let Some(n) = input.i64_any(&["weekday"]) {
        if (1..=7).contains(&n) { return n as u32; }
        if n == 0 { return 7; }
    }
    match input.str_any(&["weekday"]).map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("mon" | "monday") => 1, Some("tue" | "tuesday") => 2, Some("wed" | "wednesday") => 3,
        Some("thu" | "thursday") => 4, Some("fri" | "friday") => 5, Some("sat" | "saturday") => 6,
        Some("sun" | "sunday") => 7, _ => 1,
    }
}

fn compute_scheduled_automation_occurrences(def_id: Option<&str>, input: &Value, after_ms: Option<i64>, through_ms: Option<i64>, limit: usize) -> Vec<Value> {
    let after = after_ms.unwrap_or_else(now_ms);
    let through = through_ms.unwrap_or_else(|| after.saturating_add(31 * 86_400_000));
    if through <= after || limit == 0 { return Vec::new(); }
    let id_str = def_id.unwrap_or("schedule");
    let make_occ = |ts: i64| json!({"occurrence_id": format!("{id_str}:{ts}"), "automation_id": id_str, "scheduled_for_ms": ts, "status": "scheduled", "source": "schedule"});
    if let Some(once_ts) = input.i64_any(&["once_at_ms"]) {
        return if once_ts > after && once_ts <= through { vec![make_occ(once_ts)] } else { Vec::new() };
    }
    let freq = input.str_or(&["frequency"], "").trim().to_ascii_lowercase();
    let mut out = Vec::new();
    if freq == "interval" {
        let interval_ms = input.i64_any(&["interval_ms"]).or_else(|| input.i64_any(&["interval_seconds"]).map(|s| s.saturating_mul(1_000)))
            .or_else(|| input.i64_any(&["interval_minutes"]).map(|m| m.saturating_mul(60_000))).unwrap_or(3_600_000).max(1_000);
        let anchor = input.i64_any(&["anchor_ms"]).unwrap_or(after);
        let mut ts = if anchor > after { anchor } else {
            let remaining = interval_ms - ((i128::from(after) - i128::from(anchor)) % i128::from(interval_ms)) as i64;
            let Some(next) = after.checked_add(remaining) else { return out };
            next
        };
        while out.len() < limit && ts <= through {
            if ts > after { out.push(make_occ(ts)); }
            let Some(next) = ts.checked_add(interval_ms) else { break };
            ts = next;
        }
        return out;
    }
    // The occurrence API uses ISO weekdays. The persisted Web planner uses Sunday = 1.
    let weekday = json!(parse_schedule_iso_weekday(input) % 7 + 1);
    let (hour, minute) = parse_schedule_hour_minute(input);
    let time = format!("{hour:02}:{minute:02}");
    let cron = match freq.as_str() {
        "custom_cron" | "cron" => input.str_or(&["cron", "schedule"], "").to_owned(),
        "daily" | "weekly" | "monthly" | "hourly" | "weekdays" | "every_1m" | "every_5m" | "every_15m" | "every_30m" => {
            nola_modules::scheduler::derive_cron_from_frequency(&freq, Some(&time), Some(&weekday))
        }
        _ => return out,
    };
    let zone = nola_modules::scheduler::ScheduleZone::from_input(input);
    let day = input.u64_any(&["day_of_month", "day"]).unwrap_or(1).clamp(1, 31) as u32;
    let mut cursor = after;
    while out.len() < limit {
        let next = if freq == "monthly" && day > 1 { zone.next_monthly(cursor, day, hour, minute) } else { zone.next(&cron, cursor) };
        let Some(ts) = next.filter(|&ts| ts > cursor && ts <= through) else { break };
        out.push(make_occ(ts));
        cursor = ts;
    }
    out
}

fn plugin_connection(spec: &nola_modules::local_models_plugins::PluginModelProviderSpec, explicit_key: Option<String>) -> crate::config::ConnectionConfig {
    let conn_id = format!("plugin:{}:{}", spec.plugin_id, spec.id);
    let models: Vec<crate::config::ModelEntry> = if spec.models.is_empty() {
        spec.default_model.iter().map(|mid| crate::config::ModelEntry { id: mid.clone(), ..Default::default() }).collect()
    } else {
        spec.models.iter().map(|m| crate::config::ModelEntry {
            id: m.id.clone(), context_window: m.context_window, max_output_tokens: m.max_output_tokens,
            capabilities: Some(nola_types::ModelCapabilities { reasoning: m.reasoning, tool_calls: m.tool_calls, image_input: m.vision,
            ..Default::default() }), ..Default::default()
        }).collect()
    };
    crate::config::ConnectionConfig {
        id: conn_id, endpoint: spec.endpoint.clone(), protocol: Some(spec.protocol.clone()), provider: Some(spec.id.clone()),
        api_key: explicit_key, api_key_env: spec.api_key_env.clone(), headers: spec.headers.clone(), models,
    }
}

fn requested_bot(
    store: &Store,
    suite: &ModulesSuite,
    bot_id: &str,
    mobile_client: bool,
) -> Result<(nola_modules::bots::BotRecord, std::path::PathBuf), (&'static str, String)> {
    let bot = nola_modules::bots::try_get_bot(store, bot_id).storage_err()?
        .ok_or(("not_found", format!("bot '{bot_id}' not found")))?;
    if mobile_client && (!bot.enabled || !bot.mobile_accessible) {
        return Err(("forbidden", format!("bot '{bot_id}' is not enabled for mobile access")));
    }
    let bots_root = nola_modules::bots::default_bots_root(suite.user_home.as_deref(), &suite.workspace_root);
    Ok((bot, bots_root))
}
