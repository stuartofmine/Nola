// SPDX-License-Identifier: AGPL-3.0-only
//! Per-conversation handoff, plain text projection and ephemeral side questions.
//! The lease lives in SQLite v2 KV so a GUI, a daemon and an embedded host can
//! see the same owner. The volatile credential never enters the event journal.

use crate::{json_args::JsonValueExt, runtime_state, tui::i18n::TuiLocale};
use nola_store::{Store, StoreError};
use nola_types::{now_ms, sha256_hex, Session};
use serde_json::{json, Value};
pub(crate) use nola_modules::handoff::{host_scope, request_scope};
use nola_modules::handoff::{current_claim, key, owner, validate_record};

mod directory;
pub(crate) use directory::handoff_directory;
mod side;
pub(crate) mod transcript;
mod turn;
pub(crate) use side::{promote_side_question, side_question, side_question_with_cancel};
pub(crate) use transcript::{export_text, register_history_tool};
pub(crate) use turn::{finish_interrupted_turns, TurnPermit};

pub(crate) type Error = (&'static str, String);
use nola_store::conversation_access::HANDOFF_PREFIX as PREFIX;
use nola_store::conversation_access::{handoff_deadline as deadline, HANDOFF_TTL_MS as LEASE_MS};

pub(crate) fn locale(name: Option<&str>) -> TuiLocale {
    name.map(TuiLocale::from_lang_str)
        .unwrap_or_else(TuiLocale::detect)
}

fn failure(code: &'static str) -> Error {
    (code, code.to_owned())
}

fn storage(_: StoreError) -> Error {
    failure("storage_error")
}

fn session(store: &Store, id: &str) -> Result<Session, Error> {
    if id.is_empty() || id.len() > 256 || id.chars().any(char::is_control) {
        return Err(failure("invalid_argument"));
    }
    runtime_state::get_session_case_insensitive(store, id)
        .map_err(storage)?
        .ok_or_else(|| failure("conversation_not_found"))
}

fn view(id: &str, record: &Value, now: i64) -> Value {
    let end = deadline(record, now);
    json!({"conversation_id":id,"active":end > 0,"owned":end > 0 && owner(record),
        "expires_at_ms":end, "ttl_ms":LEASE_MS})
}

pub(crate) fn status_in_snapshot(
    snapshot: &nola_store::db::StoreSnapshot<'_>,
    id: &str,
) -> Result<Value, StoreError> {
    let record = snapshot.get_kv(&key(id))?.unwrap_or(Value::Null);
    Ok(view(id, &record, now_ms()))
}

pub(crate) fn status(store: &Store, id: &str) -> Result<Value, Error> {
    store
        .with_read_snapshot(|snapshot| status_in_snapshot(snapshot, id))
        .map_err(storage)
}

pub(crate) fn authorize(store: &Store, id: &str) -> Result<(), Error> {
    let id = runtime_state::resolve_canonical_session_id(store, id);
    validate_record(store.get_kv(&key(&id)).map_err(storage)?.as_ref())
}

/// Whether the current request scope (`X-Nola-Handoff-Key`) owns an active
/// handoff lease for `id`.
pub(crate) fn holds_active_handoff(store: &Store, id: &str) -> bool {
    let id = runtime_state::resolve_canonical_session_id(store, id);
    store
        .get_kv(&key(&id))
        .ok()
        .flatten()
        .is_some_and(|record| deadline(&record, now_ms()) > 0 && owner(&record))
}

pub(crate) fn authorize_tx(tx: &nola_store::StoreTx<'_>, id: &str) -> Result<(), StoreError> {
    validate_record(tx.get_kv(&key(id))?.as_ref())
        .map_err(|(code, _)| StoreError::Other(code.into()))
}

pub(crate) fn authorize_delete_tx(
    tx: &nola_store::StoreTx<'_>,
    id: &str,
    owners: &[String],
) -> Result<(), StoreError> {
    let canonical = runtime_state::session_in_snapshot(&tx.snapshot(), id)?;
    let root = canonical.as_ref().map_or(id, |s| s.id.as_str());
    authorize_tx(tx, root)?;
    // A claim is required only for its target. It cannot override a separate
    // active handoff on a child or another spelling of the same session.
    for other in owners.iter().filter(|s| s.as_str() != root) {
        if let Some(record) = tx.get_kv(&key(other))? {
            if deadline(&record, now_ms()) > 0 && !owner(&record) {
                return Err(StoreError::Other("conversation_locked".into()));
            }
        }
    }
    Ok(())
}

pub(crate) fn map_storage(error: StoreError) -> Error {
    match error {
        StoreError::Other(s) if s == "conversation_locked" => failure("conversation_locked"),
        StoreError::Other(s) if s == "handoff_expired" => failure("handoff_expired"),
        error => ("storage_error", error.to_string()),
    }
}

fn transition(store: &Store, id: &str, action: &str) -> Result<Value, Error> {
    let claim = current_claim()
        .ok_or_else(|| failure("invalid_handoff_key"))?;
    if !matches!(action, "acquire" | "renew" | "release") {
        return Err(failure("invalid_argument"));
    }
    let _guard = runtime_state::conversation_commit_guard();
    let _permit = if action == "acquire" {
        let owner = session(store, id)?;
        TurnPermit::for_transfer(store, &owner.id)?
    } else {
        None
    };
    let mut released = None;
    let result = store
        .with_write_tx(|tx| {
            let Some(row) = runtime_state::session_in_snapshot(&tx.snapshot(), id)? else {
                return Ok(Err(failure("conversation_not_found")));
            };
            let id = &row.id;
            if !tx.is_root_conversation(id)? {
                return Ok(Err(failure("conversation_not_found")));
            }
            let k = key(id);
            let now = now_ms();
            let prior = tx.get_kv(&k)?.unwrap_or(Value::Null);
            let active = deadline(&prior, now) > 0;
            if active && !owner(&prior) {
                return Ok(Err(failure("conversation_locked")));
            }
            if action == "release" {
                if owner(&prior) {
                    released = Some((id.clone(), prior["generation"].as_str().unwrap_or_default().to_owned()));
                }
                tx.delete_kv(&k)?;
                return Ok(Ok(view(id, &Value::Null, now)));
            }
            if action == "renew" && !active {
                return Ok(Err(failure("handoff_expired")));
            }
            // Renewals and idempotent acquires keep the current generation,
            // including an older active lease which predates this field.
            let mut record = json!({"owner":claim,"expires_at_ms":now.saturating_add(LEASE_MS)});
            if !active {
                record["generation"] = json!(nola_types::new_id());
            } else if let Some(generation) = prior.get("generation") {
                record["generation"] = generation.clone();
            }
            tx.set_kv(&k, &record)?;
            Ok(Ok(view(id, &record, now)))
        })
        .map_err(storage)??;
    if let Some((id, generation)) = released {
        crate::shared_conversation_runtime().interactions().withdraw_device_sources(&id, &generation);
    }
    crate::web_api::invalidate_read_caches(store.instance_id());
    Ok(result)
}

pub(crate) fn collaboration_active(store: &Store) -> Result<bool, Error> {
    let now = now_ms();
    Ok(side::active(store)
        || store
            .list_kv_prefix(PREFIX)
            .map_err(storage)?
            .iter()
            .any(|(_, value)| deadline(value, now) > 0))
}

pub(crate) fn dispatch(store: &Store, workspace_fallback: &std::path::Path, kind: &str, args: &Value) -> Result<Value, Error> {
    if kind == "conversation_handoff_status" && args["directory"] == true {
        let now = now_ms();
        let entries = store.list_kv_prefix(PREFIX).map_err(storage)?;
        let active: Vec<_> = entries
            .iter()
            .filter_map(|(k, v)| {
                let id = k.strip_prefix(PREFIX)?;
                (deadline(v, now) != 0).then(|| view(id, v, now))
            })
            .collect();
        return Ok(json!({"active_conversations":active}));
    }
    let id = args
        .str_non_empty(&["conversation_id", "session_id", "id"])
        .map(str::trim)
        .ok_or_else(|| failure("invalid_argument"))?;
    let language = args.str_non_empty(&["locale"]);
    match kind {
        "conversation_handoff_status" => status(store, &session(store, id)?.id),
        "conversation_handoff" => transition(store, id, args.str_or(&["action"], "")),
        "conversation_transcript" => {
            transcript::page(store, &session(store, id)?, args, locale(language))
        }
        "conversation_side_question" => {
            let answer = side_question(store, id, args.str_or(&["question"], ""), language)?;
            Ok(json!({"conversation_id":id,"answer":answer}))
        }
        "conversation_side_question_promote" => {
            side::promote_side_question(
                store,
                id,
                args.str_or(&["question"], ""),
                args.str_or(&["answer"], ""),
                workspace_fallback,
                language,
            )
        }
        _ => Err(failure("invalid_argument")),
    }
}

/// Only guard interactive submissions. Completion bookkeeping, activity events
/// and the result of an already-admitted turn must still reach their recipients.
pub(crate) fn guard_command(store: &Store, kind: &str, args: &Value) -> Result<(), Error> {
    if !matches!(
        kind,
        "conversation_queue_admission"
            | "conversation_queue_enqueue"
            | "conversation_queue_pop"
            | "conversation_queue_remove"
            | "conversation_queue_steer_now"
            | "conversation_control_patch"
            | "compact_conversation"
            | "branch_conversation"
            | "session_create"
            | "session_delete"
            | "delete_conversation"
            | "create_conversation"
            | "rename_conversation"
            | "patch_conversation_configuration"
            | "prepare_in_place_resend"
            | "select_conversation_execution"
            | "set_conversation_access"
            | "set_conversation_system_source"
            | "set_conversation_permission"
            | "import_conversation_transcript"
            | "submit_ui_interaction"
            | "respond_to_conversation_wait"
            | "request_run_cancellation"
            | "submit_task_guidance"
            | "slash_command_execute"
            | "conversation_plan"
            | "external_terminal_takeover"
            | "external_terminal_input"
            | "external_terminal_resize"
            | "external_terminal_stop"
            | "request_owned_cancellation"
            | "step_goal"
            | "prepare_remote_submission"
    ) {
        return Ok(());
    }
    let input = args
        .get("input")
        .or_else(|| args.get("command"))
        .unwrap_or(args);
    let keys = [
        "conversation_id",
        "conversationId",
        "conversationID",
        "session_id",
        "id",
    ];
    let mut ids = Vec::new();
    for obj in [input, args] {
        let id = obj
            .pointer("/interaction/identity/owner/conversation_id")
            .or_else(|| obj.pointer("/identity/owner/conversation_id"))
            .or_else(|| obj.pointer("/identity/conversation_id"))
            .and_then(Value::as_str)
            .or_else(|| obj.str_non_empty(&keys));
        if let Some(id) = id.filter(|v| !ids.contains(v)) {
            ids.push(id);
            authorize(store, id)?;
        }
    }
    Ok(())
}

/// Directory data may enter the shared read cache. Never put a requester-specific
/// 'owned' flag or credential in a cached response.
pub(crate) fn annotate_directory(store: &Store, rows: &mut [Value]) {
    let ids: Vec<_> = rows
        .iter()
        .filter_map(|row| {
            row.str_non_empty(&["id", "conversation_id", "conversationId"])
                .map(key)
        })
        .collect();
    let Ok(entries) = store.get_kv_batch(&ids) else {
        return;
    };
    if entries.is_empty() {
        return;
    }
    let now = now_ms();
    for row in rows {
        let Some(id) = row.str_non_empty(&["id", "conversation_id", "conversationId"]) else {
            continue;
        };
        if let Some(record) = entries.get(&key(id)) {
            let end = deadline(record, now);
            if end > 0 {
                row["handoff"] = json!({"active":true,"expires_at_ms":end});
                // A background list refresh must not reveal the last message
                // behind the shield on the computer or another paired device.
                if row.get("preview").is_some() {
                    row["preview"] = json!("");
                }
            }
        }
    }
}
