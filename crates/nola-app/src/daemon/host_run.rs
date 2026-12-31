// SPDX-License-Identifier: AGPL-3.0-only
//! Inspect and stop an exact foreground run when the client and its worker have separate lifetimes.
use super::build_and_store_terminal_seal;
use nola_store::Store;
use nola_types::now_ms;
use serde_json::{json, Value};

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
                    "toolCalls": tools, "status": "incomplete", "stop_reason": "interrupted", "created_at_ms": owner["started_at_ms"]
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

/// The operation ID reserves one particular replacement question. An old
/// client callback must not be able to spend it on a different message.
pub(super) fn verify_edit(prepared: &Value, user: &str, text: &str) -> Result<(), nola_store::StoreError> {
    let edited = &prepared["input"]["edited_text"];
    if prepared["user_message_id"] != user || (!edited.is_null() && edited != text) {
        return Err(nola_store::StoreError::Conflict("submission_conflict".into()));
    }
    Ok(())
}

/// One record per turn, written with the message that starts it. It is how a
/// client that lost the answer learns that a turn was already accepted.
/// An edit takes the turns it replaces with it.
pub(crate) fn record_admitted(
    tx: &nola_store::StoreTx<'_>, conv: &str, run: &str, assistant: &str, at_ms: i64, user: &str, text: &str,
) -> Result<(), nola_store::StoreError> {
    let key = format!("run_identity:{run}");
    // A client that missed the answer may send the same turn again. It must not run twice.
    if tx.snapshot().has_admitted_run(run)? {
        return Err(nola_store::StoreError::Conflict(crate::reasons::ALREADY_SENT.into()));
    }
    tx.cut_prepared_edit(conv, run, |from, prepared| {
        verify_edit(prepared, user, text)?;
        nola_engine::conversation_title::prepare_title_for_edit(tx, conv, from)
    })?;
    tx.set_kv(&key, &json!({
        "conversation_id": conv, "run_id": run, "assistant_message_id": assistant, "admitted_at_ms": at_ms,
    }))
}

/// Commit attachment resources together with their question. A stale edit
/// must leave both the resources and the old timeline unchanged.
pub(crate) fn commit_question(
    store: &Store, conv: &str, replacement: Option<(i64, i64)>, mut event: Value,
) -> Result<bool, nola_store::StoreError> {
    let originals = crate::conversation_resources::QuestionAttachments::detach(conv, &mut event, &[]);
    store.with_write_tx(|tx| {
        if let Some((from, latest)) = replacement {
            if !tx.replace_turns_with(conv, from, latest, &event, |seq| {
                nola_engine::conversation_title::prepare_title_for_edit(tx, conv, seq)
            })? { return Ok(false); }
        }
        originals.save(tx, conv)?;
        if replacement.is_some() {
            if let Some(session) = tx.get_session(conv)? {
                append_question(tx, session, "chat_user", event)?;
                return Ok(true);
            }
        }
        tx.append_event(conv, "chat_user", event, 50_000)?;
        Ok(true)
    })
}

/// The question joins the chat. A chat that has no name yet, or is new, is named after it.
pub(crate) fn append_question(
    tx: &nola_store::StoreTx<'_>, mut new_chat: nola_types::Session, kind: &str, event: Value,
) -> Result<nola_types::SessionEvent, nola_store::StoreError> {
    use nola_engine::conversation_title::{auto_title_if_placeholder, message_title, user_display_text};
    let conv = new_chat.id.clone();
    match tx.get_session(&conv)? {
        None => {
            new_chat.title = message_title(&event).unwrap_or_default();
            tx.upsert_session(&new_chat)?;
        }
        Some(mut session) => {
            let title = auto_title_if_placeholder(tx, &conv, Some(&session.title), user_display_text(&event))?;
            if let Some(title) = title.filter(|title| !title.is_empty() && *title != session.title) {
                session.title = title;
                session.updated_at_ms = now_ms();
                tx.upsert_session(&session)?;
            }
        }
    }
    tx.append_event(&conv, kind, event, 50_000)
}

/// Turns from before that record existed are known by the receipt of their end.
pub(super) fn admitted(store: &Store, run: &str) -> Result<Option<Value>, nola_store::StoreError> {
    if let Some(record) = store.get_kv(&format!("run_identity:{run}"))? { return Ok(Some(record)); }
    Ok(store.get_kv(&format!("run_terminal:{run}"))?.map(|end| json!({
        "conversation_id": end["conversation_id"], "run_id": end["run_id"], "assistant_message_id": end["assistant_message_id"],
    })))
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
    // A person who asked it to stop got what they wanted.
    let asked = store.get_kv(&format!("cancel_requested_run:{conv}:{run}"))?.is_some_and(|v| v["cancel_requested"] == true);
    let status = if asked { "cancelled" } else { "incomplete" };
    let mut stopped = owner.clone();
    stopped["status"] = json!(status);
    let key = format!("current_run:{conv}");
    store.with_write_tx(|tx| {
        let existing = tx.get_kv(&key)?.unwrap_or_default();
        if existing["run_id"] != run || existing["assistant_message_id"] != assistant {
            return Err(nola_store::StoreError::Other(
                "Foreground run changed".into(),
            ));
        }
        if existing["status"] != status {
            // The next turn knows what this one had already said.
            nola_engine::loop_runner::recover_interrupted_history(tx, conv, run, &text, &reasoning)?;
            tx.append_event(
                conv,
                "chat_assistant",
                json!({"id":assistant,"message_id":assistant,"run_id":run,
                "content":text,"reasoning":reasoning,"toolCalls":tools,"status":status,"stop_reason":(!asked).then_some("interrupted")}),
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
