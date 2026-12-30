// SPDX-License-Identifier: AGPL-3.0-only
//! CSPRNG + AES-256-GCM secret vault with atomic 0600 file writes, AAD key-binding,
//! in-process + cross-process `flock` serialization, TOCTOU-free master key creation,
//! and master-key zeroization on Drop.

use std::collections::{BTreeMap, HashMap};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use serde::{Deserialize, Serialize};

use crate::db::ensure_parent_dir;
use crate::StoreError;

fn parse_master_key(bytes: &[u8]) -> Result<[u8; 32], StoreError> {
    if bytes.len() != 32 {
        return Err(StoreError::Crypto("invalid master key length".into()));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(bytes);
    Ok(key)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct VaultFile {
    version: u32,
    entries: BTreeMap<String, EncryptedEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct EncryptedEntry {
    nonce_b64: String,
    ciphertext_b64: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(unix)]
    ctime: i64,
    #[cfg(unix)]
    ctime_nsec: i64,
}

impl FileStamp {
    fn from_metadata(meta: &fs::Metadata) -> Self {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            Self {
                modified: meta.modified().ok(),
                len: meta.len(),
                ino: meta.ino(),
                ctime: meta.ctime(),
                ctime_nsec: meta.ctime_nsec(),
            }
        }
        #[cfg(not(unix))]
        {
            Self {
                modified: meta.modified().ok(),
                len: meta.len(),
            }
        }
    }
}

struct CachedVaultFile {
    stamp: FileStamp,
    file: VaultFile,
}

/// Encrypted local secret store for API keys and OAuth tokens.
pub struct Vault {
    vault_path: PathBuf,
    lock_path: PathBuf,
    master_key: [u8; 32],
    mu: Mutex<Option<CachedVaultFile>>,
}

fn zeroize_bytes(buf: &mut [u8]) {
    for b in buf {
        unsafe { std::ptr::write_volatile(b, 0) };
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        zeroize_bytes(&mut self.master_key);
    }
}

const MAX_SHARED_VAULTS: usize = 32;

static SHARED_VAULTS: OnceLock<Mutex<HashMap<PathBuf, (Option<FileStamp>, Arc<Vault>)>>> =
    OnceLock::new();

fn file_stamp(path: &Path) -> Option<FileStamp> {
    fs::metadata(path).ok().map(|m| FileStamp::from_metadata(&m))
}

fn vault_key_path(vault_path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.key", vault_path.display()))
}

fn normalize_vault_cache_key(path: &Path) -> Result<PathBuf, StoreError> {
    ensure_parent_dir(path)?;
    if let Ok(canonical) = fs::canonicalize(path) {
        return Ok(canonical);
    }
    if let (Some(parent), Some(file_name)) = (path.parent(), path.file_name()) {
        if let Ok(canon_parent) = fs::canonicalize(parent) {
            return Ok(canon_parent.join(file_name));
        }
    }
    Ok(path.to_path_buf())
}

impl Vault {
    /// Open or reuse a process-wide shared `Vault` instance keyed by canonicalized path so
    /// its `FileStamp`-validated in-memory `CachedVaultFile` is reused across callers instead
    /// of re-opening, re-`flock`-ing, and re-parsing on every config load.
    pub fn open_shared(path: &Path) -> Result<Arc<Self>, StoreError> {
        let key = normalize_vault_cache_key(path)?;
        let key_path = vault_key_path(&key);
        let current_key_stamp = file_stamp(&key_path);
        let pool = SHARED_VAULTS.get_or_init(|| Mutex::new(HashMap::new()));
        {
            let guard = pool.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((cached_stamp, existing)) = guard.get(&key) {
                if current_key_stamp.is_some() && *cached_stamp == current_key_stamp {
                    return Ok(Arc::clone(existing));
                }
            }
        }
        let opened = Arc::new(Self::open(key.clone())?);
        let fresh_key_stamp = file_stamp(&key_path);
        let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((cached_stamp, existing)) = guard.get(&key) {
            if fresh_key_stamp.is_some() && *cached_stamp == fresh_key_stamp {
                return Ok(Arc::clone(existing));
            }
        }
        if guard.len() >= MAX_SHARED_VAULTS && !guard.contains_key(&key) {
            guard.retain(|cached_path, _| vault_key_path(cached_path).exists());
            if guard.len() >= MAX_SHARED_VAULTS {
                if let Some(evict_key) = guard.keys().next().cloned() {
                    guard.remove(&evict_key);
                }
            }
        }
        guard.insert(key, (fresh_key_stamp, Arc::clone(&opened)));
        Ok(opened)
    }

    /// Open or initialize a vault at `vault_path` (key stored in `<vault_path>.key` with mode 0600).
    pub fn open(vault_path: PathBuf) -> Result<Self, StoreError> {
        ensure_parent_dir(&vault_path)?;
        let lock_path = PathBuf::from(format!("{}.lock", vault_path.display()));
        let _flock = acquire_blocking_flock(&lock_path)?;

        let key_path = PathBuf::from(format!("{}.key", vault_path.display()));
        let master_key = match fs::read(&key_path) {
            Ok(bytes) => parse_master_key(&bytes)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let mut key = [0u8; 32];
                getrandom::getrandom(&mut key)
                    .map_err(|e| StoreError::Crypto(format!("csprng failed: {e}")))?;
                let mut opts = OpenOptions::new();
                opts.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                match opts.open(&key_path) {
                    Ok(mut f) => {
                        f.write_all(&key)?;
                        f.sync_all()?;
                        drop(f);
                        protect_private_path(&key_path)?;
                        key
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                        parse_master_key(&fs::read(&key_path)?)?
                    }
                    Err(err) => return Err(StoreError::Io(err)),
                }
            }
            Err(e) => return Err(StoreError::Io(e)),
        };

        Ok(Self {
            vault_path,
            lock_path,
            master_key,
            mu: Mutex::new(None),
        })
    }

    fn lock_cache(&self) -> Result<std::sync::MutexGuard<'_, Option<CachedVaultFile>>, StoreError> {
        self.mu
            .lock()
            .map_err(|_| StoreError::Other("vault mutex poisoned".into()))
    }

    fn persist_and_cache(
        &self,
        cache: &mut Option<CachedVaultFile>,
        file: VaultFile,
    ) -> Result<(), StoreError> {
        let serialized = serde_json::to_vec_pretty(&file)?;
        *cache = None;
        atomic_write_restricted(&self.vault_path, &serialized)?;
        if let Ok(meta) = fs::metadata(&self.vault_path) {
            *cache = Some(CachedVaultFile {
                stamp: FileStamp::from_metadata(&meta),
                file,
            });
        }
        Ok(())
    }

    pub fn set_secret(&self, name: &str, plaintext: &str) -> Result<(), StoreError> {
        self.set_secrets([(name, plaintext)])
    }

    /// A batch of credential updates uses one lock and one file replacement.
    pub fn set_secrets<'a>(
        &self, entries: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Result<(), StoreError> {
        self.write_secrets(entries, true)
    }

    /// Keep the first writer's identity if two clients enroll concurrently.
    /// The existence check and insertion share the same cross-process lock.
    pub fn set_secret_if_absent(&self, name: &str, plaintext: &str) -> Result<(), StoreError> {
        self.write_secrets([(name, plaintext)], false)
    }

    fn write_secrets<'a>(
        &self, entries: impl IntoIterator<Item = (&'a str, &'a str)>, replace: bool,
    ) -> Result<(), StoreError> {
        let mut entries = entries.into_iter().peekable();
        if entries.peek().is_none() { return Ok(()); }
        let mut cache = self.lock_cache()?;
        let _flock = acquire_blocking_flock(&self.lock_path)?;

        let mut file = self
            .load_file_cached(&mut cache)?
            .cloned()
            .unwrap_or_else(|| VaultFile {
                version: 2,
                entries: BTreeMap::new(),
            });
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.master_key));
        file.version = 2;
        let mut changed = false;
        for (name, plaintext) in entries {
            if !replace && file.entries.contains_key(name) {
                continue;
            }
            changed = true;
            let mut nonce_bytes = [0u8; 12];
            getrandom::getrandom(&mut nonce_bytes)
                .map_err(|e| StoreError::Crypto(format!("nonce csprng failed: {e}")))?;
            let nonce = Nonce::from_slice(&nonce_bytes);
            let ct = cipher
                .encrypt(
                    nonce,
                    Payload {
                        msg: plaintext.as_bytes(),
                        aad: name.as_bytes(),
                    },
                )
                .map_err(|_| StoreError::Crypto("aes-gcm encryption failed".into()))?;
            file.entries.insert(
                name.to_string(),
                EncryptedEntry {
                    nonce_b64: B64.encode(nonce_bytes),
                    ciphertext_b64: B64.encode(ct),
                },
            );
            zeroize_bytes(&mut nonce_bytes);
        }
        if changed {
            self.persist_and_cache(&mut cache, file)?;
        }
        Ok(())
    }

    pub fn get_secret(&self, name: &str) -> Result<Option<String>, StoreError> {
        let mut cache = self.lock_cache()?;
        let _flock = acquire_blocking_flock(&self.lock_path)?;
        let Some(file) = self.load_file_cached(&mut cache)? else {
            return Ok(None);
        };
        let Some(entry) = file.entries.get(name) else {
            return Ok(None);
        };
        let nonce_bytes = B64
            .decode(&entry.nonce_b64)
            .map_err(|e| StoreError::Crypto(format!("invalid nonce base64: {e}")))?;
        if nonce_bytes.len() != 12 {
            return Err(StoreError::Crypto("invalid nonce length".into()));
        }
        let ct = B64
            .decode(&entry.ciphertext_b64)
            .map_err(|e| StoreError::Crypto(format!("invalid ciphertext base64: {e}")))?;
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.master_key));
        let pt = cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: &ct,
                    aad: name.as_bytes(),
                },
            )
            .map_err(|_| StoreError::Crypto("aes-gcm authentication failed".into()))?;
        let s = match String::from_utf8(pt) {
            Ok(valid) => valid,
            Err(e) => {
                let mut leaked = e.into_bytes();
                zeroize_bytes(&mut leaked);
                return Err(StoreError::Crypto("non-utf8 secret".into()));
            }
        };
        Ok(Some(s))
    }

    pub fn delete_secret(&self, name: &str) -> Result<bool, StoreError> {
        self.delete_secrets([name])
    }

    pub fn delete_secrets<'a>(&self, names: impl IntoIterator<Item = &'a str>) -> Result<bool, StoreError> {
        let mut cache = self.lock_cache()?;
        let _flock = acquire_blocking_flock(&self.lock_path)?;

        let mut file = match self.load_file_cached(&mut cache)? {
            Some(existing) => existing.clone(),
            None => return Ok(false),
        };
        let before = file.entries.len();
        for name in names { file.entries.remove(name); }
        let removed = file.entries.len() != before;
        if removed {
            self.persist_and_cache(&mut cache, file)?;
        }
        Ok(removed)
    }

    pub fn list_keys(&self) -> Result<Vec<String>, StoreError> {
        let mut cache = self.lock_cache()?;
        let _flock = acquire_blocking_flock(&self.lock_path)?;
        let Some(file) = self.load_file_cached(&mut cache)? else {
            return Ok(Vec::new());
        };
        Ok(file.entries.keys().cloned().collect())
    }

    fn load_file_cached<'a>(
        &self,
        cache: &'a mut Option<CachedVaultFile>,
    ) -> Result<Option<&'a VaultFile>, StoreError> {
        let meta = match fs::metadata(&self.vault_path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                *cache = None;
                return Ok(None);
            }
            Err(e) => return Err(StoreError::Io(e)),
        };
        let stamp = FileStamp::from_metadata(&meta);
        let cache_hit = cache.as_ref().is_some_and(|c| c.stamp == stamp);
        if !cache_hit {
            let mut f = match File::open(&self.vault_path) {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    *cache = None;
                    return Ok(None);
                }
                Err(e) => return Err(StoreError::Io(e)),
            };
            let opened_stamp = FileStamp::from_metadata(&f.metadata()?);
            let mut raw = Vec::new();
            f.read_to_end(&mut raw)?;
            let file: VaultFile = serde_json::from_slice(&raw)?;
            *cache = Some(CachedVaultFile {
                stamp: opened_stamp,
                file,
            });
        }
        Ok(cache.as_ref().map(|c| &c.file))
    }
}

struct FileLockGuard {
    _file: File,
}

#[cfg(windows)]
impl Drop for FileLockGuard {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
        use windows_sys::Win32::System::IO::OVERLAPPED;

        unsafe {
            let mut overlapped: OVERLAPPED = std::mem::zeroed();
            let _ = UnlockFileEx(
                self._file.as_raw_handle() as HANDLE,
                0,
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            );
        }
    }
}

fn acquire_blocking_flock(lock_path: &Path) -> Result<FileLockGuard, StoreError> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        loop {
            let rc = unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX) };
            if rc == 0 {
                break;
            }
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::Interrupted {
                return Err(StoreError::Io(err));
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::HANDLE;
        use windows_sys::Win32::Storage::FileSystem::{LockFileEx, LOCKFILE_EXCLUSIVE_LOCK};
        use windows_sys::Win32::System::IO::OVERLAPPED;

        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        let ok = unsafe {
            LockFileEx(
                f.as_raw_handle() as HANDLE,
                LOCKFILE_EXCLUSIVE_LOCK,
                0,
                u32::MAX,
                u32::MAX,
                &mut overlapped,
            )
        };
        if ok == 0 {
            return Err(StoreError::Io(std::io::Error::last_os_error()));
        }
    }
    Ok(FileLockGuard { _file: f })
}

/// Tighten filesystem permissions on `path` so only the current OS user can access it.
///
/// - On Unix: sets mode `0o600`.
/// - On Windows: replaces the DACL with a protected DACL granting `FILE_ALL_ACCESS`
///   exclusively to the current process token user SID, stripping inherited ACEs.
pub fn protect_private_path(path: &Path) -> Result<(), StoreError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE};
        use windows_sys::Win32::Security::Authorization::{
            SetEntriesInAclW, SetNamedSecurityInfoW, EXPLICIT_ACCESS_W, NO_MULTIPLE_TRUSTEE,
            SET_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_USER, TRUSTEE_W,
        };
        use windows_sys::Win32::Security::{
            GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION, NO_INHERITANCE,
            PROTECTED_DACL_SECURITY_INFORMATION, TOKEN_QUERY, TOKEN_USER,
        };
        use windows_sys::Win32::Storage::FileSystem::FILE_ALL_ACCESS;
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

        let mut token: HANDLE = 0;
        let opened = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) };
        if opened == 0 || token == 0 {
            return Err(StoreError::Io(std::io::Error::last_os_error()));
        }

        let res: Result<(), StoreError> = (|| {
            let mut needed: u32 = 0;
            unsafe {
                let _ = GetTokenInformation(
                    token,
                    TokenUser,
                    std::ptr::null_mut(),
                    0,
                    &mut needed,
                );
            }
            if needed == 0 {
                return Err(StoreError::Io(std::io::Error::last_os_error()));
            }
            let word_size = std::mem::size_of::<usize>();
            let words = (needed as usize).div_ceil(word_size);
            let mut buf = vec![0usize; words];
            let buf_bytes = (buf.len() * word_size) as u32;
            let got = unsafe {
                GetTokenInformation(
                    token,
                    TokenUser,
                    buf.as_mut_ptr() as *mut c_void,
                    buf_bytes,
                    &mut needed,
                )
            };
            if got == 0 {
                return Err(StoreError::Io(std::io::Error::last_os_error()));
            }
            let token_user = unsafe { &*(buf.as_ptr() as *const TOKEN_USER) };
            let user_sid = token_user.User.Sid;
            if user_sid.is_null() {
                return Err(StoreError::Other(
                    "failed to resolve current Windows user SID for private ACL".into(),
                ));
            }

            let ea = EXPLICIT_ACCESS_W {
                grfAccessPermissions: FILE_ALL_ACCESS,
                grfAccessMode: SET_ACCESS,
                grfInheritance: NO_INHERITANCE,
                Trustee: TRUSTEE_W {
                    pMultipleTrustee: std::ptr::null_mut(),
                    MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                    TrusteeForm: TRUSTEE_IS_SID,
                    TrusteeType: TRUSTEE_IS_USER,
                    ptstrName: user_sid as *mut u16,
                },
            };

            let mut new_dacl: *mut ACL = std::ptr::null_mut();
            let acl_rc = unsafe { SetEntriesInAclW(1, &ea, std::ptr::null(), &mut new_dacl) };
            if acl_rc != ERROR_SUCCESS || new_dacl.is_null() {
                return Err(StoreError::Io(std::io::Error::from_raw_os_error(
                    acl_rc as i32,
                )));
            }

            let wide_path: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let sec_rc = unsafe {
                SetNamedSecurityInfoW(
                    wide_path.as_ptr(),
                    SE_FILE_OBJECT,
                    DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    new_dacl,
                    std::ptr::null(),
                )
            };
            unsafe {
                let _ = LocalFree(new_dacl as _);
            }
            if sec_rc != ERROR_SUCCESS {
                return Err(StoreError::Io(std::io::Error::from_raw_os_error(
                    sec_rc as i32,
                )));
            }
            Ok(())
        })();

        unsafe {
            let _ = CloseHandle(token);
        }
        res
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        Ok(())
    }
}

/// Rename `from` onto `to`, retrying briefly on Windows when antivirus or a concurrent reader
/// momentarily holds a handle (`ERROR_ACCESS_DENIED` = 5, `ERROR_SHARING_VIOLATION` = 32, or
/// `ErrorKind::PermissionDenied`).
pub(crate) fn rename_with_windows_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        const MAX_ATTEMPTS: usize = 5;
        let mut last_err = None;
        for attempt in 0..MAX_ATTEMPTS {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    let retryable = e.kind() == std::io::ErrorKind::PermissionDenied
                        || matches!(e.raw_os_error(), Some(5 | 32));
                    if !retryable || attempt + 1 == MAX_ATTEMPTS {
                        return Err(e);
                    }
                    last_err = Some(e);
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::Other, "rename failed after retries")
        }))
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)
    }
}

/// Write `bytes` to a unique temp file with owner-only `0600` (or Windows current-user DACL)
/// permissions BEFORE atomic rename, cleaning up the temp file on any error.
pub fn atomic_write_restricted(path: &Path, bytes: &[u8]) -> Result<(), StoreError> {
    let mut suffix = [0u8; 8];
    getrandom::getrandom(&mut suffix)
        .map_err(|e| StoreError::Crypto(format!("temp suffix csprng failed: {e}")))?;
    let suffix_hex: String = suffix.iter().map(|b| format!("{b:02x}")).collect();
    let tmp_path = PathBuf::from(format!("{}.tmp.{suffix_hex}", path.display()));

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(&tmp_path)?;
    let write_res = f.write_all(bytes).and_then(|_| f.sync_all());
    drop(f);
    let res: Result<(), StoreError> = (|| {
        write_res?;
        protect_private_path(&tmp_path)?;
        rename_with_windows_retry(&tmp_path, path)?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }
    #[cfg(windows)]
    {
        let _ = protect_private_path(path);
    }
    Ok(())
}
