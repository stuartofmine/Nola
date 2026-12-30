// SPDX-License-Identifier: AGPL-3.0-only
//! Inspect and stop an exact foreground run when the client and its worker have separate lifetimes.
use super::{build_and_store_terminal_seal, run_journal};
use nola_store::Store;
use nola_types::now_ms;
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// The process birth time distinguishes a surviving Mac model worker from a reused PID.
#[cfg(target_os = "macos")]
pub(crate) fn host_worker_birth(pid: u32) -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::proc_bsdinfo>::uninit();
    let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
    let read = unsafe {
        libc::proc_pidinfo(
            i32::try_from(pid).ok()?,
            libc::PROC_PIDTBSDINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if read != size {
        return None;
    }
    let info = unsafe { info.assume_init() };
    Some(info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec)
}

#[cfg(target_os = "linux")]
pub(super) fn parse_linux_proc_stat_starttime(stat: &str) -> Option<u64> {
    let (_, after_comm) = stat.rsplit_once(')')?;
    // Field 3 (state) is index 0 after ')'; field 22 (starttime) is index 19.
    after_comm.split_whitespace().nth(19)?.parse::<u64>().ok()
}

#[cfg(target_os = "linux")]
pub(crate) fn host_worker_birth(pid: u32) -> Option<u64> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    parse_linux_proc_stat_starttime(&stat)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) fn host_worker_birth(_: u32) -> Option<u64> {
    None
}

#[cfg(unix)]
pub(crate) fn host_worker_alive(owner: &Value) -> Option<bool> {
    let pid = i32::try_from(owner["host_worker_pid"].as_u64()?)
        .ok()
        .filter(|pid| *pid > 1)?;
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    if let Some(expected) = owner.get("host_worker_birth").and_then(|v| v.as_u64()) {
        if let Some(actual) = host_worker_birth(pid as u32) {
            return Some(actual == expected);
        }
        // An inaccessible process may still be running. Only ESRCH proves it exited.
    }
    Some(
        unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH),
    )
}

#[cfg(windows)]
pub(crate) fn host_worker_alive(owner: &Value) -> Option<bool> {
    let pid = u32::try_from(owner["host_worker_pid"].as_u64()?).ok().filter(|pid| *pid > 1)?;
    nola_store::service_lock::windows_pid_alive(pid)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn host_worker_alive(_: &Value) -> Option<bool> {
    None
}

/// Embedded clients can be killed between committing a streaming frame and
/// committing the final transcript. Never retry the provider or a device tool.
pub(crate) fn recover_embedded_turns(store: &Store) -> Result<(), nola_store::StoreError> {
    for (key, owner) in store.list_kv_prefix("embedded_turn:")? {
        if host_worker_alive(&owner) != Some(false) {
            continue;
        }
        let (Some(conv), Some(run), Some(assistant), Some(seq), Some(user)) = (
            owner["conversation_id"].as_str(),
            owner["run_id"].as_str(),
            owner["assistant_message_id"].as_str(),
            owner["user_seq"].as_i64(),
            owner["user_message_id"].as_str(),
        ) else {
            continue;
        };
        if key != format!("embedded_turn:{conv}") || run.is_empty() || assistant.is_empty() {
            continue;
        }
        let (text, reasoning, tools) = match read_partial_output(store, conv, run, assistant) {
            Ok(parts) => parts,
            Err(error) => {
                eprintln!("Embedded journal recovery deferred: {error}");
                continue;
            }
        };
        if owner["automation_occurrence_id"].is_string() {
            super::automation_run::close_unfinished(store, &owner);
        }
        store.with_write_tx(|tx| {
            if tx.get_kv(&key)?.as_ref() != Some(&owner) {
                return Ok(());
            }
            if tx.get_session(conv)?.is_some()
                && !tx.conversation_deleted(conv)?
                && tx.is_unanswered_message(conv, seq, user)?
                && !(text.is_empty() && reasoning.is_empty() && tools.is_empty())
            {
                nola_engine::loop_runner::recover_interrupted_history(
                    tx, conv, run, &text, &reasoning,
                )?;
                tx.append_event(conv, "chat_assistant", json!({
                    "id": assistant, "message_id": assistant, "run_id": run,
                    "role": "assistant", "content": text, "reasoning": reasoning,
                    "toolCalls": tools, "status": "incomplete", "created_at_ms": owner["started_at_ms"]
                }), 50_000)?;
            }
            tx.delete_kv(&key)?;
            Ok(())
        })?;
    }
    Ok(())
}

fn read_partial_output(
    store: &Store,
    conv: &str,
    run: &str,
    assistant: &str,
) -> Result<(String, String, Vec<Value>), nola_store::StoreError> {
    let mut parts = store.list_module_records_with_prefix::<Value>(
        "assistant_journal_part",
        &format!("{conv}:{run}:"),
    )?;
    parts.sort_by_key(|p| {
        p["order_key"]["position"]
            .as_str()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(0)
    });
    let mut text = String::new();
    let mut reasoning = String::new();
    let mut tools = Vec::new();
    for part in parts {
        if part["identity"]["assistant_message_id"] != assistant
            || part["identity"]["conversation_id"] != conv
            || part["identity"]["run_id"] != run
        {
            continue;
        }
        let Some(id) = part["part_id"].as_str() else {
            continue;
        };
        let meta = &part["metadata"]["data"];
        if part["metadata"]["kind"] == "tool" {
            let read_body = |field: &str| -> Result<Value, nola_store::StoreError> {
                let raw = store.get_kv(&format!(
                    "assistant_journal_content:{conv}:{run}:{id}:{field}"
                ))?;
                Ok(raw
                    .and_then(|v| serde_json::from_str::<Value>(v["text"].as_str()?).ok())
                    .map(|v| v["value"].clone())
                    .unwrap_or_default())
            };
            let output = read_body("tool_output")?;
            tools.push(json!({"id":meta["tool_call_id"],"call_id":meta["tool_call_id"],
                "name":meta["capability_id"], "arguments":read_body("tool_input")?,
                "is_error":meta["state"] != "completed", "summary":output["summary"],"output":output}));
            continue;
        }
        let (field, output) = match part["metadata"]["kind"].as_str() {
            Some("text") => ("markdown", &mut text),
            Some("reasoning") => ("reasoning_summary", &mut reasoning),
            _ => continue,
        };
        if let Some(body) = store.get_kv(&format!(
            "assistant_journal_content:{conv}:{run}:{id}:{field}"
        ))? {
            output.push_str(body["text"].as_str().unwrap_or_default());
        }
    }
    Ok((text, reasoning, tools))
}

/// The host process died without emitting its final transcript event. Keep the
/// exact journal attached to the interrupted message when the client reopens.
pub(super) fn finish_dead_host_worker(
    store: &Store,
    owner: &Value,
) -> Result<Value, nola_store::StoreError> {
    let conv = owner["conversation_id"].as_str().unwrap_or_default();
    let run = owner["run_id"].as_str().unwrap_or_default();
    let assistant = owner["assistant_message_id"].as_str().unwrap_or_default();
    if let Some(terminal) = store.get_kv(&format!("run_terminal:{run}"))? {
        return Ok(terminal);
    }
    let (text, reasoning, tools) = read_partial_output(store, conv, run, assistant)?;
    let mut stopped = owner.clone();
    stopped["status"] = json!("incomplete");
    let key = format!("current_run:{conv}");
    store.with_write_tx(|tx| {
        let existing = tx.get_kv(&key)?.unwrap_or_default();
        if existing["run_id"] != run || existing["assistant_message_id"] != assistant {
            return Err(nola_store::StoreError::Other(
                "Foreground run changed".into(),
            ));
        }
        if existing["status"] != "incomplete" {
            tx.append_event(
                conv,
                "chat_assistant",
                json!({"id":assistant,"message_id":assistant,
                "content":text,"reasoning":reasoning,"toolCalls":tools,"status":"incomplete"}),
                50_000,
            )?;
            tx.set_kv(&key, &stopped)?;
        }
        Ok(())
    })?;
    build_and_store_terminal_seal(store, &stopped, &format!("{assistant}:text"))?;
    store
        .get_kv(&format!("run_terminal:{run}"))?
        .ok_or_else(|| nola_store::StoreError::Other("Missing terminal receipt".into()))
}

pub(super) fn request_cancellation(
    store: &Store,
    input: &Value,
) -> Result<Value, (&'static str, String)> {
    let field = |name: &str| {
        input[name]
            .as_str()
            .filter(|v| !v.trim().is_empty())
            .ok_or(("invalid_argument", format!("Missing {name}")))
    };
    let raw_conv = field("conversation_id")?;
    let conv_owned = crate::runtime_state::resolve_canonical_session_id(store, raw_conv);
    let conv = conv_owned.as_str();
    let run = field("expected_run_id")?;
    let assistant = field("assistant_message_id")?;
    let cancel = field("cancellation_id")?;
    if let Some(owner) = store
        .get_kv(&format!("current_run:{conv}"))
        .map_err(|e| ("storage_error", e.to_string()))?
    {
        if owner["run_id"] == run
            && owner["assistant_message_id"] == assistant
            && host_worker_alive(&owner) == Some(false)
        {
            finish_dead_host_worker(store, &owner).map_err(|e| ("storage_error", e.to_string()))?;
        }
    }
    // A turn inside this process hears it at once. A worker process reads the request from the Store.
    let heard = crate::shared_conversation_runtime().request_cancel_run(conv, run);
    let outcome = store
        .with_write_tx(|tx| {
            if let Some(terminal) = tx.get_kv(&format!("run_terminal:{run}"))? {
                if terminal["conversation_id"] == conv
                    && terminal["assistant_message_id"] == assistant
                {
                    return Ok(Some(("already_terminal", terminal)));
                }
            }
            let owner = tx
                .get_kv(&format!("current_run:{conv}"))?
                .unwrap_or(Value::Null);
            if owner["run_id"] != run
                || owner["assistant_message_id"] != assistant
                || owner["source_host_id"].is_string()
            {
                return Ok(heard.then_some(("cancellation_committed", Value::Null)));
            }
            let key = format!("cancel_requested_run:{conv}:{run}");
            let disposition = if tx
                .get_kv(&key)?
                .is_some_and(|v| v["cancel_requested"] == true)
            {
                "already_cancelling"
            } else {
                tx.set_kv(
                    &key,
                    &json!({"run_id":run, "cancel_requested":true,
            "requested_at_ms": now_ms(), "cancellation_id":cancel}),
                )?;
                "cancellation_committed"
            };
            Ok(Some((disposition, Value::Null)))
        })
        .map_err(|e| ("storage_error", e.to_string()))?;
    let (disposition, terminal) = outcome.ok_or(("conflict", "Foreground run changed".into()))?;
    Ok(
        json!({"conversation_id":conv,"run_id":run,"assistant_message_id":assistant,
    "cancellation_id":cancel,"disposition":disposition,"terminal_result":terminal["result"],
    "result_digest":terminal["result_digest"]}),
    )
}

pub(super) fn inspect(
    store: &Store,
    conv_id: &str,
    run_id: &str,
    assistant_message_id: &str,
    active_run_val: Option<&Value>,
) -> Result<Value, (&'static str, String)> {
    let read = |key: String| {
        store
            .get_kv(&key)
            .map_err(|e| ("storage_error", e.to_string()))
    };
    if let Some(terminal) = read(format!("run_terminal:{run_id}"))? {
        if terminal["conversation_id"] != conv_id
            || terminal["assistant_message_id"] != assistant_message_id
        {
            return Ok(json!({"state": "identity_mismatch"}));
        }
        return Ok(json!({
            "state": "terminal",
            "result": terminal["result"],
            "result_digest": terminal["result_digest"],
            "completed_at_ms": terminal["completed_at_ms"]
        }));
    }
    let Some(owner) = active_run_val else {
        return Ok(json!({"state": "missing"}));
    };
    if owner["run_id"] != run_id || owner["assistant_message_id"] != assistant_message_id {
        return Ok(json!({"state": "identity_mismatch"}));
    }
    let invocation = read(format!("exact_run_invocation:{conv_id}:{run_id}"))?;
    let effects =
        run_journal::dispatch_load_run_delivery_ownership(store, &json!({"run_id": run_id}))?;
    let owners = effects["owners"].as_array();
    let mut deliveries = BTreeMap::<&str, usize>::new();
    for effect in owners.into_iter().flatten() {
        let state = effect["delivery"]["state"].as_str().unwrap_or("pending");
        *deliveries.entry(state).or_default() += 1;
    }
    Ok(json!({
        "state": "active",
        "run_status": owner["status"].as_str().unwrap_or("running"),
        "source_host_id": owner["source_host_id"],
        "has_session_lease": false,
        "checkpoint_present": invocation.as_ref().is_some_and(|v| v["checkpoint_json"].is_string()),
        "pending_effect_count": owners.map_or(0, Vec::len),
        "deliveries": deliveries.into_iter().map(|(state, count)| json!({"state":state,"count":count})).collect::<Vec<_>>()
    }))
}
