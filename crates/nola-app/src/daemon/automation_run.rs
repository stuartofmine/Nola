// SPDX-License-Identifier: AGPL-3.0-only
//! One scheduled run and the turn that carries it out. The scheduler of each platform claims the run.
//! The turn takes it over in the transaction that admits it, and its terminal seal closes it.

use crate::json_args::{pick_i64, pick_str, JsonValueExt, KvExt, StorageErrExt};
use nola_modules::ModulesSuite;
use nola_store::{Store, StoreError, StoreTx};
use nola_types::now_ms;
use serde_json::{json, Value};

type RunResult = Result<Value, (&'static str, String)>;

pub(crate) struct ScheduledTurn<'a> {
    pub conversation: &'a str,
    pub run: &'a str,
    pub user_message: &'a str,
    pub assistant_message: &'a str,
    pub config_digest: &'a str,
}

pub(crate) fn conversation_for(id: &str) -> String {
    format!("automation:{id}:conversation")
}

pub(crate) fn bind_sources(tx: &StoreTx<'_>, conversation: &str, run: &Value) -> Result<(), StoreError> {
    tx.bind_scheduled_sources(conversation, run.str_or(&["automation_id"], ""),
        run["definition_revision"].as_i64().unwrap_or(1))
}

/// Gives a claimed run to this turn. A worker whose claim ran out, or a second turn, gets an error.
pub(crate) fn bind(tx: &StoreTx<'_>, lease: &Value, turn: &ScheduledTurn<'_>) -> Result<String, StoreError> {
    let expired = || StoreError::Other("Automation lease is no longer valid".into());
    let id = lease.str_non_empty(&["occurrence_id"]).ok_or_else(expired)?;
    let run = tx.get_module_record::<Value>("automation_run", id)?.unwrap_or_default();
    if turn.conversation != conversation_for(id) || run["status"] != "running" || run["definition_revision"] != lease["definition_revision"]
        || run["worker_id"] != lease["worker_id"] || run["lease_token"] != lease["lease_token"]
        || lease.str_non_empty(&["lease_token"]).is_none()
        || run["lease_until_ms"].as_i64().unwrap_or_default() <= now_ms()
    { return Err(expired()); }
    let key = format!("automation_exec_state:{id}");
    let mut state = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
    if !state["binding"].is_null() { return Err(StoreError::Other("Automation occurrence already bound".into())); }
    bind_sources(tx, turn.conversation, &run)?;
    state["identity"] = json!({
        "conversation_id": turn.conversation, "submission_id": turn.run,
        "user_message_id": turn.user_message, "assistant_message_id": turn.assistant_message
    });
    state["binding"] = json!({
        "occurrence_id": id, "definition_revision": run["definition_revision"], "conversation_id": turn.conversation,
        "submission_id": turn.run, "run_id": turn.run, "assistant_message_id": turn.assistant_message,
        "invocation_config_digest": turn.config_digest, "bound_at_ms": now_ms()
    });
    tx.set_kv(&key, &state)?;
    Ok(id.to_owned())
}

/// What the task of this lease adds to the turn. A lease nobody handed out adds nothing: `bind` turns it down.
pub(crate) fn blocks(suite: &ModulesSuite, lease: &Value, workspace: &std::path::Path) -> Result<Vec<nola_types::FrozenSystemBlock>, StoreError> {
    let Some(run) = lease.str_non_empty(&["occurrence_id"])
        .map(|id| suite.store.get_module_record::<Value>("automation_run", id)).transpose()?.flatten() else { return Ok(Vec::new()) };
    match suite.store.get_module_record::<Value>("automation", run.str_or(&["automation_id"], ""))? {
        Some(definition) => nola_modules::scheduler::turn_blocks(suite, &definition, workspace),
        None => Ok(Vec::new()),
    }
}

/// A claimed run whose worker went away before a turn took it over. Another worker may claim it:
/// the first one can no longer bind it.
pub(super) fn left_behind(tx: &StoreTx<'_>, id: &str, now: i64) -> Result<Option<Value>, StoreError> {
    let Some(run) = tx.get_module_record::<Value>("automation_run", id)? else { return Ok(None) };
    let expired = run["status"] == "running" && run["lease_until_ms"].as_i64().is_some_and(|end| end <= now);
    let bound = tx.get_kv(&format!("automation_exec_state:{id}"))?.is_some_and(|state| !state["binding"].is_null());
    Ok((expired && !bound).then_some(run))
}

/// A turn that went away without a result, for example because the app was closed, still ends its run.
/// A run that has its result keeps it.
pub(crate) fn close_unfinished(store: &Store, turn: &Value) {
    let mut run = turn.clone();
    run["status"] = json!("incomplete");
    let part = format!("{}:text", turn.str_or(&["assistant_message_id"], ""));
    if let Err(error) = super::build_and_store_terminal_seal(store, &run, &part) {
        eprintln!("[Nola] scheduled run could not be closed: {error}");
    }
}

pub(super) fn observe(store: &Store, suite: &ModulesSuite, args: &Value) -> RunResult {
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
        "conversation_id": conversation_for(occ_id),
        "submission_id": format!("automation:{occ_id}:submission"),
        "user_message_id": format!("automation:{occ_id}:user"),
        "assistant_message_id": format!("automation:{occ_id}:assistant"),
    }));
    Ok(json!({
        "phase": phase, "latest_worker_observation": latest_worker, "identity": identity,
        "binding": binding, "run_status": run_status, "terminal": terminal, "receipt": receipt,
        "notification_delivered": obs_state.bool_any(&["notification_delivered"]).unwrap_or(false),
    }))
}

pub(super) fn reconcile(store: &Store, args: &Value) -> RunResult {
    let input = args.get("input").unwrap_or(args);
    let occ_id = pick_str(&[input, args], &["occurrence_id", "run_id", "execution_id", "id"])
        .ok_or(("invalid_argument", "missing 'occurrence_id'".into()))?;
    let reconciled_at = pick_i64(&[input, args], &["reconciled_at_ms"]).unwrap_or_else(now_ms);
    let key = format!("automation_exec_state:{occ_id}");
    // The process of an open run may have died. Asking for the run of its chat closes it with a result.
    let open = store.kv_opt(&key).filter(|state| state["binding"].is_object() && !state["terminal"].is_object());
    if let Some(chat) = open.as_ref().and_then(|state| state["binding"]["conversation_id"].as_str()) { super::foreground_run(store, chat)?; }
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
}

pub(super) fn observe_worker(store: &Store, suite: &ModulesSuite, args: &Value) -> RunResult {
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
}

pub(super) fn acknowledge_notice(store: &Store, args: &Value) -> RunResult {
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
}
