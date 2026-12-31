// SPDX-License-Identifier: AGPL-3.0-only
//! The native runner and the HTTP Host can be separate processes with
//! independent InteractionHubs. Serialize only turns of the same conversation.
//! No token, prompt, PID, timer or durable "busy" bit survives a crash.
use super::*;
use std::{fs, io};

pub(crate) struct TurnPermit {
    // Dropped first: what every list shows ends before the lock is free.
    _shown: Option<crate::live_chats::Turn>,
    _file: Option<fs::File>,
}

fn file_lock(path: &std::path::Path, id: &str) -> io::Result<fs::File> {
    let path = path.canonicalize()?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let folder = parent.join(".nola-turns");
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&folder)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(&folder);
    match created {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    if !folder.symlink_metadata()?.is_dir() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let name = sha256_hex(format!("{}\0{}", path.display(), id.to_ascii_lowercase()).as_bytes());
    let lock = folder.join(name);
    match lock.symlink_metadata() {
        Ok(info) if !info.is_file() => return Err(io::ErrorKind::InvalidInput.into()),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut flags = fs::OpenOptions::new();
    flags.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        flags
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .mode(0o600);
    }
    let file = flags.open(lock)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    file.try_lock().map_err(io::Error::from)?;
    Ok(file)
}

/// Closes a turn whose process died before it could store a result, so every
/// client shows what had arrived and says why it ends there. The caller holds
/// the permit of the conversation. That proves that nothing still runs it.
fn finish_interrupted_turn(store: &Store, id: &str) -> Result<(), StoreError> {
    store.with_write_tx(|tx| {
        let Some((message, state)) = tx.unanswered_chat_message(id)? else { return Ok(()) };
        // A supervised worker closes its own run, with its receipt.
        let supervised = match tx.get_kv(&format!("current_run:{id}"))?.as_ref().and_then(|run| run["run_id"].as_str()) {
            Some(run) => tx.get_kv(&format!("run_terminal:{run}"))?.is_none(),
            None => false,
        };
        if supervised || tx.conversation_deleted(id)? { return Ok(()); }
        let Some(session) = tx.get_session(id)? else { return Ok(()) };
        let history = state.as_ref().and_then(|s| s["history"].as_array()).map(Vec::as_slice).unwrap_or_default();
        let reply = history.iter().rposition(|m| m["role"] == "user").map_or(history, |last| &history[last + 1..]);
        let joined = |field: &str| {
            let parts: Vec<&str> = reply.iter().filter(|m| m["role"] == "assistant").filter_map(|m| m[field].as_str()).collect();
            nola_engine::loop_runner::join_assistant_segments(&parts)
        };
        let mut event = json!({
            "content": joined("content"), "reasoning": joined("reasoning"), "toolCalls": [],
            "status": "incomplete", "stop_reason": "interrupted",
        });
        if message["run_id"].is_string() { event["run_id"] = message["run_id"].clone(); }
        tx.append_event(id, "chat_assistant", event, 50_000)?;
        // The user did nothing here, so the chat keeps its place in the list.
        tx.upsert_session(&session)
    })
}

/// Chats that a client can show right after it starts. The next message in an
/// older chat closes an interrupted turn there.
pub(crate) fn finish_interrupted_turns(store: &Store) {
    let Ok(recent) = store.list_root_sessions(200) else { return };
    for session in recent {
        if matches!(store.with_read_snapshot(|tx| tx.unanswered_chat_message(&session.id)), Ok(Some(_))) {
            let _ = TurnPermit::reserve(store, &session.id);
        }
    }
    crate::live_chats::forget_stopped_processes(store);
}

impl TurnPermit {
    fn lock(store: &Store, id: &str) -> Result<Self, Error> {
        let path = store.database_path().map_err(storage)?;
        let file = path.map(|p| file_lock(&p, id)).transpose().map_err(|err| {
            if err.kind() == io::ErrorKind::WouldBlock {
                failure("conversation_busy")
            } else {
                failure("storage_error")
            }
        })?;
        Ok(Self { _shown: None, _file: file })
    }

    /// Whether a turn of this or another process runs right now.
    pub(crate) fn is_taken(store: &Store, id: &str) -> bool {
        Self::lock(store, id).is_err_and(|(code, _)| code == "conversation_busy")
    }

    pub(crate) fn reserve(store: &Store, id: &str) -> Result<Self, Error> {
        let mut guard = Self::lock(store, id)?;
        authorize(store, id)?;
        if let Err(error) = finish_interrupted_turn(store, id) {
            eprintln!("Recovery of an interrupted turn deferred: {error}");
        }
        guard._shown = Some(crate::live_chats::Turn::begin(store, id));
        Ok(guard)
    }

    pub(super) fn for_transfer(store: &Store, id: &str) -> Result<Option<Self>, Error> {
        // When this very Host owns the active run, the new device can join
        // its live stream and answer pending interactions. Never steal an
        // approval from a different runner which this Host cannot drive.
        if crate::shared_conversation_runtime()
            .active_run_id(id)
            .is_some()
        {
            return Ok(None);
        }
        Self::lock(store, id).map(Some)
    }
}
