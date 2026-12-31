// SPDX-License-Identifier: AGPL-3.0-only
//! Single-writer exclusive file lock (`flock`) and deterministic `<db>.service.json`
//! discovery synced with `apps/macos/Services/MacApplicationServiceClient.swift`.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::db::{ensure_parent_dir, Store};
use crate::vault::atomic_write_restricted;
use crate::StoreError;

/// Shared UDS Application Service protocol version (matched by macOS Swift client).
pub const PROTOCOL_VERSION: u32 = 1;

/// JSON record written to `<db_path>.service.json` by the active single-writer daemon.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceDiscovery {
    pub socket_path: String,
    pub pid: u32,
    pub euid: u32,
    pub protocol_version: u32,
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Canonical database path resolving nearest existing ancestor via `canonicalize`,
/// lexically normalized first to match `MacApplicationServiceClient.databaseIdentityPath(for:)`.
pub fn database_identity_path(db_path: &Path) -> String {
    let raw_abs = if db_path.is_absolute() {
        db_path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(db_path)
    };
    let abs = normalize_lexically(&raw_abs);
    let mut ancestor = abs.as_path();
    let mut tail: Vec<String> = Vec::new();
    loop {
        if let Ok(resolved) = fs::canonicalize(ancestor) {
            let mut full = resolved;
            for seg in tail.into_iter().rev() {
                full.push(seg);
            }
            return full.to_string_lossy().into_owned();
        }
        let Some(name) = ancestor.file_name() else {
            return abs.to_string_lossy().into_owned();
        };
        tail.push(name.to_string_lossy().into_owned());
        let Some(parent) = ancestor.parent() else {
            return abs.to_string_lossy().into_owned();
        };
        ancestor = parent;
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 14_695_981_039_346_656_037;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(1_099_511_628_211);
    }
    hash
}

/// Exact 64-bit FNV-1a hash matching `MacApplicationServiceClient.databaseIdentityHash`.
pub fn database_identity_hash(db_path: &Path) -> u64 {
    fnv1a_64(database_identity_path(db_path).as_bytes())
}

fn ensure_private_dir(dir: &Path) -> Result<(), StoreError> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

fn open_lock_file(lock_path: &Path) -> Result<File, StoreError> {
    if let Some(parent) = lock_path.parent() {
        ensure_private_dir(parent)?;
    }
    let mut open_opts = OpenOptions::new();
    open_opts.create(true).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.custom_flags(libc::O_NOFOLLOW).mode(0o600);
    }
    let file = open_opts.open(lock_path)?;
    #[cfg(windows)]
    {
        let _ = crate::vault::protect_private_path(lock_path);
    }
    Ok(file)
}

fn try_lock_file_exclusive(file: &File) -> Result<bool, StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        loop {
            let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
            if rc == 0 {
                return Ok(true);
            }
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            if err.kind() == std::io::ErrorKind::WouldBlock {
                return Ok(false);
            }
            return Err(StoreError::Io(err));
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::{ERROR_LOCK_VIOLATION, HANDLE};
        use windows_sys::Win32::Storage::FileSystem::{
            LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
        };
        use windows_sys::Win32::System::IO::OVERLAPPED;

        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            LockFileEx(
                file.as_raw_handle() as HANDLE,
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            )
        };
        if ok != 0 {
            return Ok(true);
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
            return Ok(false);
        }
        Err(StoreError::Io(err))
    }
}

fn unlock_file_on_windows(file: &File) {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
        use windows_sys::Win32::System::IO::OVERLAPPED;

        unsafe {
            let mut overlapped: OVERLAPPED = std::mem::zeroed();
            let _ = UnlockFileEx(
                file.as_raw_handle() as HANDLE,
                0,
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            );
        }
    }
    #[cfg(not(windows))]
    {
        let _ = file;
    }
}

/// Deterministic UDS socket path for a database file.
pub fn default_socket_path(db_path: &Path) -> PathBuf {
    let hash = database_identity_hash(db_path);
    PathBuf::from(format!("/tmp/nola-application-v{PROTOCOL_VERSION}-{hash:016x}.sock"))
}

/// Path to the authoritative service discovery JSON sidecar next to the database.
pub fn discovery_path(db_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.service.json", db_path.display()))
}

#[cfg(windows)]
pub fn windows_pid_alive(pid: u32) -> Option<bool> {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle as usize == 0 {
            let err = std::io::Error::last_os_error().raw_os_error();
            return (err == Some(windows_sys::Win32::Foundation::ERROR_INVALID_PARAMETER as i32)).then_some(false);
        }
        let mut exit_code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut exit_code);
        let _ = CloseHandle(handle);
        (ok != 0).then_some(exit_code == STILL_ACTIVE as u32)
    }
}

/// Exclusive lock guard held for the lifetime of a single-writer Nola daemon.
pub struct ServiceLock {
    _lock_file: File,
    discovery_file: PathBuf,
    discovery: ServiceDiscovery,
}

impl ServiceLock {
    /// Acquire non-blocking exclusive lock on `<db_path>.lock` and publish `<db_path>.service.json`.
    pub fn acquire(db_path: &Path, socket_path: &Path) -> Result<Self, StoreError> {
        ensure_parent_dir(db_path)?;
        let lock_path = PathBuf::from(format!("{}.lock", db_path.display()));
        let lock_file = open_lock_file(&lock_path)?;
        if !try_lock_file_exclusive(&lock_file)? {
            return Err(StoreError::LockBusy(format!(
                "another Nola single-writer holds {}",
                lock_path.display()
            )));
        }

        #[cfg(unix)]
        let euid = unsafe { libc::geteuid() };
        #[cfg(not(unix))]
        let euid = 0u32;

        let discovery = ServiceDiscovery {
            socket_path: socket_path.to_string_lossy().into_owned(),
            pid: std::process::id(),
            euid,
            protocol_version: PROTOCOL_VERSION,
        };
        let discovery_file = discovery_path(db_path);
        let bytes = serde_json::to_vec_pretty(&discovery)?;
        atomic_write_restricted(&discovery_file, &bytes)?;

        Ok(Self {
            _lock_file: lock_file,
            discovery_file,
            discovery,
        })
    }

    pub fn discovery(&self) -> &ServiceDiscovery {
        &self.discovery
    }
}

impl Drop for ServiceLock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.discovery_file);
        unlock_file_on_windows(&self._lock_file);
    }
}

fn store_lock_scope(store: &Store) -> (String, Option<PathBuf>) {
    match store.database_path().ok().flatten() {
        Some(db_path) => (
            database_identity_path(&db_path),
            Some(PathBuf::from(format!("{}.locks", db_path.display()))),
        ),
        None => (format!("memory:{}", store.instance_id()), None),
    }
}

fn sanitize_lock_namespace(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(32)
        .collect();
    if clean.is_empty() { "res".into() } else { clean }
}

fn active_resource_leases() -> &'static Mutex<HashSet<String>> {
    static LEASES: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    LEASES.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Non-blocking exclusive ownership lease scoped to `(database, namespace, resource_id)`.
/// Enforces single-owner semantics both across threads in the current process and across
/// separate processes sharing the same on-disk SQLite database (e.g. IM channel pollers).
pub struct ExclusiveResourceLease {
    file: Option<File>,
    key: String,
}

impl ExclusiveResourceLease {
    pub fn try_acquire(store: &Store, namespace: &str, resource_id: &str) -> Option<Self> {
        let (db_key, lock_dir) = store_lock_scope(store);
        let key = format!("{db_key}\0{namespace}\0{resource_id}");
        {
            let mut held = active_resource_leases()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !held.insert(key.clone()) {
                return None;
            }
        }
        let mut lease = Self { file: None, key };
        if let Some(dir) = lock_dir {
            let safe_ns = sanitize_lock_namespace(namespace);
            let hash = fnv1a_64(resource_id.as_bytes());
            let lock_path = dir.join(format!("{safe_ns}-{hash:016x}.lock"));
            let file = match open_lock_file(&lock_path) {
                Ok(f) => f,
                Err(_) => return None,
            };
            match try_lock_file_exclusive(&file) {
                Ok(true) => lease.file = Some(file),
                Ok(false) | Err(_) => return None,
            }
        }
        Some(lease)
    }
}

impl Drop for ExclusiveResourceLease {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            unlock_file_on_windows(&file);
            drop(file);
        }
        let mut held = active_resource_leases()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        held.remove(&self.key);
    }
}

struct SessionSlot {
    held: Mutex<bool>,
    cv: Condvar,
}

fn session_slots() -> &'static Mutex<HashMap<String, Weak<SessionSlot>>> {
    static SLOTS: OnceLock<Mutex<HashMap<String, Weak<SessionSlot>>>> = OnceLock::new();
    SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Blocking, cancellable per-session turn lock scoped to `(database, session_id)`.
/// Serializes all resumable turns and compactions targeting the same `session_state:{id}`
/// across IM channels, webhooks, Web/Daemon/CLI/TUI surfaces, and OS processes.
pub struct SessionTurnLock {
    file: Option<File>,
    slot: Arc<SessionSlot>,
}

impl SessionTurnLock {
    pub fn acquire(
        store: &Store,
        session_id: &str,
        cancel: Option<&AtomicBool>,
    ) -> Result<Self, StoreError> {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            return Err(StoreError::LockBusy("cancelled".into()));
        }
        let (db_key, lock_dir) = store_lock_scope(store);
        let key = format!("{db_key}\0{session_id}");
        let slot = {
            let mut map = session_slots().lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
                existing
            } else {
                if map.len() > 256 {
                    map.retain(|_, weak| weak.strong_count() > 0);
                }
                let created = Arc::new(SessionSlot {
                    held: Mutex::new(false),
                    cv: Condvar::new(),
                });
                map.insert(key, Arc::downgrade(&created));
                created
            }
        };

        {
            let mut held = slot.held.lock().unwrap_or_else(|e| e.into_inner());
            while *held {
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    return Err(StoreError::LockBusy("cancelled".into()));
                }
                held = if cancel.is_some() {
                    slot.cv
                        .wait_timeout(held, Duration::from_millis(25))
                        .unwrap_or_else(|e| e.into_inner())
                        .0
                } else {
                    slot.cv.wait(held).unwrap_or_else(|e| e.into_inner())
                };
            }
            *held = true;
        }

        let mut guard = Self { file: None, slot };
        if let Some(dir) = lock_dir {
            let hash = fnv1a_64(session_id.as_bytes());
            let lock_path = dir.join(format!("session-turn-{hash:016x}.lock"));
            let file = open_lock_file(&lock_path)?;
            loop {
                if try_lock_file_exclusive(&file)? {
                    guard.file = Some(file);
                    break;
                }
                if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
                    return Err(StoreError::LockBusy("cancelled".into()));
                }
                std::thread::sleep(Duration::from_millis(15));
            }
        }
        Ok(guard)
    }
}

impl Drop for SessionTurnLock {
    fn drop(&mut self) {
        if let Some(file) = self.file.take() {
            unlock_file_on_windows(&file);
            drop(file);
        }
        let mut held = self.slot.held.lock().unwrap_or_else(|e| e.into_inner());
        *held = false;
        self.slot.cv.notify_one();
    }
}
