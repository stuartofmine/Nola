// SPDX-License-Identifier: AGPL-3.0-only
//! The native runner and the HTTP Host can be separate processes with
//! independent InteractionHubs. Serialize only turns of the same conversation.
//! No token, prompt, PID, timer or durable "busy" bit survives a crash.
use super::*;
use std::{fs, io};

pub(crate) struct TurnPermit {
    _file: Option<fs::File>,
}

fn file_lock(path: &std::path::Path, id: &str) -> io::Result<fs::File> {
    let path = path.canonicalize()?;
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let folder = parent.join(".nola-turns");
    let mut dir = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        dir.mode(0o700);
    }
    match dir.create(&folder) {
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
        Ok(Self { _file: file })
    }

    pub(crate) fn reserve(store: &Store, id: &str) -> Result<Self, Error> {
        let guard = Self::lock(store, id)?;
        authorize(store, id)?;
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
