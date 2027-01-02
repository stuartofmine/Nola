// SPDX-License-Identifier: AGPL-3.0-only
//! One scheduled run and the turn that carries it out. The scheduler of each platform claims the run.
//! The turn takes it over in the transaction that admits it, and its terminal seal closes it.

use crate::json_args::{pick_i64, pick_str, JsonValueExt, KvExt, StorageErrExt};
use nola_modules::scheduler::{record_run_end, ChannelNews, RunEnd};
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
    let phase = if terminal.is_some() || matches!(run_status.as_deref(), Some("completed" | "succeeded" | "failed" | "cancelled" | "skipped")) {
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
    }))
}

pub(super) fn reconcile(store: &Store, args: &Value) -> RunResult {
    let input = args.get("input").unwrap_or(args);
    let occ_id = pick_str(&[input, args], &["occurrence_id", "run_id", "execution_id", "id"])
        .ok_or(("invalid_argument", "missing 'occurrence_id'".into()))?;
    let key = format!("automation_exec_state:{occ_id}");
    // The process of an open run may have died. Asking for the run of its chat closes it with a result.
    let open = store.kv_opt(&key).filter(|state| state["binding"].is_object() && !state["terminal"].is_object());
    if let Some(chat) = open.as_ref().and_then(|state| state["binding"]["conversation_id"].as_str()) { super::foreground_run(store, chat)?; }
    Ok(store.kv_opt(&key).map_or(Value::Null, |mut state| state["receipt"].take()))
}

/// The turn of a run came to its end, which closes the run. Both are written at once, so no client has to come back for it.
pub(crate) fn settle(tx: &StoreTx<'_>, occ_id: &str, seal: &Value) -> Result<Option<ChannelNews>, StoreError> {
    let key = format!("automation_exec_state:{occ_id}");
    let mut state = tx.get_kv(&key)?.filter(Value::is_object).unwrap_or_else(|| json!({}));
    state["terminal"] = seal.clone();
    let result = &seal["result"];
    let status = match result["value"]["kind"].as_str() {
        Some("cancelled") => Some("cancelled"),
        Some("failed" | "blocked" | "incomplete") => Some("failed"),
        Some("answered" | "delegation_accepted" | "action_completed") => Some("completed"),
        _ => None,
    };
    let ours = state["binding"]["occurrence_id"] == occ_id && state["binding"]["run_id"] == result["run_id"]
        && state["binding"]["conversation_id"] == result["conversation_id"];
    let run = if ours && state["receipt"].is_null() { tx.get_module_record::<Value>("automation_run", occ_id)? } else { None };
    let mut news = None;
    if let (Some(status), Some(mut run)) = (status, run) {
        run["status"] = json!(status);
        run["finished_at_ms"] = seal["completed_at_ms"].clone();
        run["updated_at_ms"] = json!(now_ms());
        run["lease_token"] = Value::Null;
        run["lease_until_ms"] = Value::Null;
        tx.put_module_record("automation_run", occ_id, &run)?;
        state["receipt"] = json!({"binding": state["binding"], "terminal": seal, "reconciled_at_ms": now_ms()});
        news = record_turn_end(tx, &run, &state["receipt"])?;
    }
    tx.set_kv(&key, &state)?;
    Ok(news)
}

/// Closes the claimed runs whose worker went away, when Nola starts. Somebody can still take up a claim that ran out a moment ago.
pub(crate) fn close_left(store: &Store) -> Result<usize, StoreError> {
    const TAKEN_UP_MS: i64 = 60 * 60 * 1000;
    let mut closed = 0;
    for run in store.unfinished_automation_runs()? {
        // The scheduler of a computer closes its own.
        if run["lease_token"].is_null() { continue; }
        let id = run.str_or(&["id"], "");
        if let Some(state) = store.get_kv(&format!("automation_exec_state:{id}"))?.filter(|state| state["binding"].is_object()) {
            // Asking for the run of a chat closes it when its process died.
            if let Some(chat) = state["binding"]["conversation_id"].as_str() { let _ = super::foreground_run(store, chat); }
            // A version before this one could leave a turn that had ended with a run that had not.
            if state["terminal"].is_object() {
                let news = store.with_write_tx(|tx| settle(tx, id, &state["terminal"]))?;
                send(store, news);
            }
            continue;
        }
        if run["lease_until_ms"].as_i64().is_none_or(|end| end + TAKEN_UP_MS > now_ms()) { continue; }
        let news = store.with_write_tx(|tx| {
            let Some(mut run) = left_behind(tx, id, now_ms())? else { return Ok(None) };
            (run["status"], run["finished_at_ms"], run["updated_at_ms"]) = (json!("launch_failed"), json!(now_ms()), json!(now_ms()));
            (run["lease_token"], run["lease_until_ms"]) = (Value::Null, Value::Null);
            tx.put_module_record("automation_run", id, &run)?;
            closed += 1;
            record_run_end(tx, &RunEnd { run: &run, conversation: None, status: "incomplete", text: "", error: Some("interrupted"), needs_approval: false })
        })?;
        send(store, news);
    }
    Ok(closed)
}

/// The app waits for the command, not for the network.
pub(crate) fn send(store: &Store, news: Option<ChannelNews>) {
    let Some(news) = news else { return };
    let store = store.clone();
    std::thread::spawn(move || news.send(&store));
}

/// The chat of a run holds what the turn said, or why it has nothing to say.
fn record_turn_end(tx: &StoreTx<'_>, run: &Value, receipt: &Value) -> Result<Option<ChannelNews>, StoreError> {
    let (chat, kind) = (receipt["binding"]["conversation_id"].as_str(), receipt["terminal"]["result"]["value"]["kind"].as_str().unwrap_or("failed"));
    let last = chat.map(|chat| tx.last_event(chat, &crate::notices::ENDINGS)).transpose()?.flatten();
    let why = last.as_ref().map(|event| crate::notices::ending(event).2).filter(|why| !why.is_empty());
    let done = matches!(kind, "answered" | "action_completed" | "delegation_accepted");
    record_run_end(tx, &RunEnd {
        run, conversation: chat, status: kind, text: last.as_ref().and_then(|event| event.payload.str_any(&["content"])).unwrap_or_default(),
        // A turn that left no word ended with its app.
        error: (!done).then(|| why.as_deref().unwrap_or(if kind == "incomplete" { "interrupted" } else { "other" })), needs_approval: kind == "blocked",
    })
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
    let mut news = None;
    let seen = store.with_write_tx(|tx| {
        let Some(mut run) = tx.get_module_record::<Value>("automation_run", occ_id)? else { return Ok(json!(false)); };
        if worker_id.is_none() || lease_token.is_none() || run.str_any(&["worker_id"]) != worker_id
            || run.str_any(&["lease_token"]) != lease_token { return Ok(json!(false)); }
        let key = format!("automation_exec_state:{occ_id}");
        let mut state = tx.get_kv(&key)?.unwrap_or_else(|| json!({}));
        let kind = observation.str_or(&["kind"], "");
        state["latest_worker_observation"] = observation.clone();
        state["observed_at_ms"] = json!(observed_at_ms);
        if matches!(kind, "exited" | "disconnected" | "admission_requested" | "launch_failed") { state["uncertain"] = json!(true); }
        // The worker gave up before a turn began, or its source had nothing new.
        if matches!(kind, "launch_failed" | "skipped") {
            if !state["binding"].is_null() { return Ok(json!(false)); }
            run["status"] = json!(kind);
            run["finished_at_ms"] = json!(observed_at_ms);
            run["lease_token"] = Value::Null;
            run["lease_until_ms"] = Value::Null;
            let why = observation.str_or(&["detail", "error"], "");
            let failed = kind == "launch_failed";
            if failed { run["error_json"] = json!(observation.to_string()); }
            news = record_run_end(tx, &RunEnd {
                run: &run, conversation: None, status: if failed { "failed" } else { kind }, text: "", error: failed.then_some(why), needs_approval: false,
            })?;
        }
        run["updated_at_ms"] = json!(observed_at_ms);
        tx.set_kv(&key, &state)?;
        tx.put_module_record("automation_run", occ_id, &run)?;
        Ok(json!(true))
    }).storage_err()?;
    send(store, news);
    Ok(seen)
}
