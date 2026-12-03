// SPDX-License-Identifier: Apache-2.0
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

#[cfg(not(target_os = "macos"))]
pub(crate) fn host_worker_birth(_: u32) -> Option<u64> {
    None
}

#[cfg(unix)]
pub(super) fn host_worker_alive(owner: &Value) -> Option<bool> {
    let pid = i32::try_from(owner["host_worker_pid"].as_u64()?)
        .ok()
        .filter(|pid| *pid > 1)?;
    #[cfg(target_os = "macos")]
    if let Some(expected) = owner.get("host_worker_birth").and_then(|v| v.as_u64()) {
        return Some(host_worker_birth(pid as u32) == Some(expected));
    }
    Some(
        unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() != Some(libc::ESRCH),
    )
}

#[cfg(not(unix))]
pub(super) fn host_worker_alive(_: &Value) -> Option<bool> {
    None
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
        if part["identity"]["assistant_message_id"] != assistant {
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
    build_and_store_terminal_seal(store, &stopped, &format!("{assistant}:text"));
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
    let conv = field("conversation_id")?;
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
                return Ok(None);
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn host_worker_alive_rejects_mismatched_or_unreadable_birth() {
        let pid = std::process::id();
        let birth = host_worker_birth(pid).expect("current process birth time");
        assert_eq!(
            host_worker_alive(&json!({
                "host_worker_pid": pid,
                "host_worker_birth": birth,
            })),
            Some(true)
        );
        assert_eq!(
            host_worker_alive(&json!({
                "host_worker_pid": pid,
                "host_worker_birth": birth.wrapping_add(1),
            })),
            Some(false)
        );
        // PID 1 is filtered out (> 1), and an unreachable/non-existent PID with a birth
        // timestamp must return Some(false) without falling back to kill(pid, 0).
        assert_eq!(
            host_worker_alive(&json!({
                "host_worker_pid": i32::MAX as u64,
                "host_worker_birth": birth,
            })),
            Some(false)
        );
    }
}
