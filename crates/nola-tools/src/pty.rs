// SPDX-License-Identifier: AGPL-3.0-only
//! Native interactive PTY sessions (`pty_exec`: `exec`, `write`, `read`, `screenshot`, `resize`,
//! `list`, `close`) backed by POSIX `openpty` + `vt100` terminal screen emulation.
//! Maintains a bounded (2 MiB) append-only output log for non-destructive offset-based reading.

#[cfg(unix)]
use std::collections::BTreeMap;
#[cfg(unix)]
use std::ffi::{OsStr, OsString};
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(unix)]
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
use nola_types::{now_ms, PermissionProfile};
use nola_types::{CapabilityDomain, ToolExecutionResult, ToolSchema, ToolSpec, ToolTier};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use serde_json::json;
use serde_json::Value;

#[cfg(unix)]
use crate::file_pipeline::{path_within_workspace, resolve_path};
#[cfg(unix)]
use crate::output_store::utf8_byte_slice;
#[cfg(unix)]
use crate::process_util::prune_exited_entries;
#[cfg(unix)]
use crate::sandbox::SandboxMode;
use crate::{ToolContext, ToolHandler};

#[cfg(unix)]
const MAX_PTY_SESSIONS: usize = 8;
#[cfg(unix)]
const MAX_RETAINED_EXITED_PTY_SESSIONS: usize = MAX_PTY_SESSIONS;
#[cfg(unix)]
const DEFAULT_COLS: u16 = 120;
#[cfg(unix)]
const DEFAULT_ROWS: u16 = 36;
#[cfg(unix)]
const MAX_PTY_LOG_BYTES: usize = 2 * 1024 * 1024;
#[cfg(unix)]
const DEFAULT_READ_MAX_BYTES: usize = 8 * 1024;
#[cfg(unix)]
const MAX_READ_MAX_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    pub rows: u16,
    pub cols: u16,
    pub pixel_width: u16,
    pub pixel_height: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PtySessionInfo {
    pub session_id: String,
    pub command: String,
    pub cwd: String,
    pub running: bool,
    pub exit_code: Option<i32>,
    pub cols: u16,
    pub rows: u16,
    pub started_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_session_id: Option<String>,
}

/// Thread-safe manager for interactive PTY terminal sessions.
#[derive(Default)]
pub struct PtyManager {
    #[cfg(unix)]
    sessions: Mutex<BTreeMap<String, Arc<unix_pty::PtySession>>>,
    #[cfg(unix)]
    reserved_slots: AtomicUsize,
    #[cfg(unix)]
    next_id: Mutex<u64>,
}

impl PtyManager {
    /// Cheap ownership-aware liveness check for a host pruning its terminal cache.
    pub fn is_session_running(&self, _id: &str, _owner: &str) -> bool {
        #[cfg(unix)]
        {
            self.sessions.lock().unwrap_or_else(|e| e.into_inner()).get(_id)
                .is_some_and(|s| s.owner_session_id.as_deref() == Some(_owner) && s.is_running())
        }
        #[cfg(not(unix))]
        false
    }

    pub fn list_session_infos(&self) -> Vec<PtySessionInfo> {
        #[cfg(unix)]
        {
            let Ok(guard) = self.sessions.lock() else {
                return Vec::new();
            };
            guard
                .iter()
                .map(|(id, s)| {
                    let sz = s.size();
                    PtySessionInfo {
                        session_id: id.clone(),
                        command: s.command.clone(),
                        cwd: s.cwd.display().to_string(),
                        running: s.is_running(),
                        exit_code: s.exit_code(),
                        cols: sz.cols,
                        rows: sz.rows,
                        started_at_ms: s.started_at_ms,
                        ended_at_ms: s.ended_at_ms(),
                        owner_session_id: s.owner_session_id.clone(),
                    }
                })
                .collect()
        }
        #[cfg(not(unix))]
        {
            Vec::new()
        }
    }

    pub fn list_sessions(&self) -> Vec<Value> {
        self.list_session_infos()
            .into_iter()
            .filter_map(|info| serde_json::to_value(info).ok())
            .collect()
    }

    pub fn close_for_conversation(&self, _owner: &str) {
        #[cfg(unix)]
        {
            let removed: Vec<_> = self.sessions.lock().unwrap()
                .extract_if(.., |_, session| session.owner_session_id.as_deref() == Some(_owner))
                .map(|(_, session)| session)
                .collect();
            for session in removed {
                session.close();
            }
        }
    }

    pub fn close_all(&self) {
        #[cfg(unix)]
        {
            let drained = {
                let Ok(mut guard) = self.sessions.lock() else {
                    return;
                };
                std::mem::take(&mut *guard)
            };
            for (_, s) in drained {
                s.close();
            }
        }
    }

    #[cfg(unix)]
    fn alloc_id(&self) -> String {
        let mut n = self.next_id.lock().unwrap();
        *n += 1;
        format!("pty_{}", *n)
    }

    #[cfg(unix)]
    fn prune_exited_locked(sessions: &mut BTreeMap<String, Arc<unix_pty::PtySession>>) {
        prune_exited_entries(sessions, MAX_RETAINED_EXITED_PTY_SESSIONS, |id, s| {
            (!s.is_running()).then(|| {
                let ended = s.ended_at_ms().unwrap_or(s.started_at_ms);
                let seq = id
                    .strip_prefix("pty_")
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(u64::MAX);
                (ended, s.started_at_ms, seq)
            })
        });
    }
}

#[cfg(unix)]
mod unix_pty {
    use super::*;
    use std::ffi::CString;
    use std::fs::File;
    use std::io::{Read, Write};
    use std::os::unix::io::{AsRawFd, FromRawFd};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::thread;

    /// Bounded append-only PTY output log (up to 2 MiB in-memory) supporting
    /// non-destructive offset-based reads without losing unread bytes.
    #[derive(Default)]
    pub(super) struct PtyOutputLog {
        /// ANSI-stripped UTF-8 text buffer.
        buf: String,
        /// Monotonic byte offset of `buf[0]`.
        base_offset: usize,
        /// Cursor for callers omitting an explicit `offset`.
        default_cursor: usize,
        /// Incomplete trailing UTF-8 bytes carried across `read()` chunks.
        pending_utf8: Vec<u8>,
    }

    impl PtyOutputLog {
        pub(super) fn append(&mut self, raw: &[u8]) {
            let mut data = Vec::with_capacity(self.pending_utf8.len() + raw.len());
            data.extend_from_slice(&self.pending_utf8);
            data.extend_from_slice(raw);
            self.pending_utf8.clear();

            let mut decoded = String::with_capacity(data.len());
            let mut pos = 0usize;
            while pos < data.len() {
                match std::str::from_utf8(&data[pos..]) {
                    Ok(valid) => {
                        decoded.push_str(valid);
                        break;
                    }
                    Err(err) => {
                        let valid_len = err.valid_up_to();
                        if valid_len > 0 {
                            if let Ok(valid) = std::str::from_utf8(&data[pos..pos + valid_len]) {
                                decoded.push_str(valid);
                            }
                            pos += valid_len;
                        }
                        if let Some(err_len) = err.error_len() {
                            decoded.push('\u{FFFD}');
                            pos += err_len;
                        } else {
                            self.pending_utf8.extend_from_slice(&data[pos..]);
                            break;
                        }
                    }
                }
            }

            let cleaned = crate::shell_pipeline::strip_ansi(&decoded);
            if cleaned.is_empty() {
                return;
            }
            self.buf.push_str(&cleaned);
            if self.buf.len() > MAX_PTY_LOG_BYTES {
                let excess = self.buf.len() - MAX_PTY_LOG_BYTES;
                let mut drop_to = excess;
                while drop_to < self.buf.len() && !self.buf.is_char_boundary(drop_to) {
                    drop_to += 1;
                }
                self.buf.drain(..drop_to);
                self.base_offset = self.base_offset.saturating_add(drop_to);
                if self.default_cursor < self.base_offset {
                    self.default_cursor = self.base_offset;
                }
            }
        }

        pub(super) fn flush_pending(&mut self) {
            if self.pending_utf8.is_empty() {
                return;
            }
            let leftover = std::mem::take(&mut self.pending_utf8);
            let cleaned = crate::shell_pipeline::strip_ansi(&String::from_utf8_lossy(&leftover));
            if !cleaned.is_empty() {
                self.buf.push_str(&cleaned);
            }
        }

        fn total_bytes(&self) -> usize {
            self.base_offset.saturating_add(self.buf.len())
        }

        pub(super) fn read_slice(&mut self, offset: Option<usize>, max_bytes: usize) -> Value {
            let total = self.total_bytes();
            let requested = offset.unwrap_or(self.default_cursor);
            let clamped = requested.max(self.base_offset).min(total);
            let rel_start = clamped - self.base_offset;
            let cap = max_bytes.clamp(1, MAX_READ_MAX_BYTES);
            let (slice, actual_rel_start, actual_rel_end) =
                utf8_byte_slice(&self.buf, rel_start, cap);
            let actual_offset = self.base_offset + actual_rel_start;
            let next_offset = self.base_offset + actual_rel_end;
            let content = slice.to_string();
            let bytes_returned = content.len();
            if offset.is_none() {
                self.default_cursor = next_offset;
            }
            json!({
                "content": content,
                "offset": actual_offset,
                "bytes_returned": bytes_returned,
                "next_offset": next_offset,
                "base_offset": self.base_offset,
                "total_bytes": total,
                "has_more": next_offset < total
            })
        }
    }

    fn waitpid_eintr(pid: libc::pid_t, status: &mut libc::c_int) -> libc::pid_t {
        loop {
            let rc = unsafe { libc::waitpid(pid, status, 0) };
            if rc < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            return rc;
        }
    }

    /// Close all inherited file descriptors `>= min_fd` in a post-`fork()` child.
    /// MUST remain strictly async-signal-safe (no heap allocation, no `opendir`/`closedir`).
    unsafe fn close_inherited_fds_from(min_fd: libc::c_int, fallback_max_fd: libc::c_int) {
        #[cfg(any(target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
        {
            let _ = fallback_max_fd;
            libc::closefrom(min_fd);
            return;
        }

        #[cfg(target_os = "linux")]
        {
            if libc::syscall(
                libc::SYS_close_range,
                min_fd as libc::c_uint,
                libc::c_uint::MAX,
                0 as libc::c_uint,
            ) == 0
            {
                return;
            }
        }

        #[cfg(not(any(target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
        {
            for fd in min_fd..fallback_max_fd {
                libc::close(fd);
            }
        }
    }

    // Multiple clients can poll an idle PTY. Render each parser revision at
    // most once, under the same lock that processes bytes and resizes it.
    struct ScreenState {
        parser: vt100::Parser,
        rendered: Option<String>,
    }

    pub struct PtySession {
        pub command: String,
        pub cwd: PathBuf,
        pub started_at_ms: i64,
        ended_at_ms: Arc<Mutex<Option<i64>>>,
        pub owner_session_id: Option<String>,
        pid: libc::pid_t,
        master_writer: Mutex<File>,
        parser: Arc<Mutex<ScreenState>>,
        output_log: Arc<Mutex<PtyOutputLog>>,
        size: Mutex<PtySize>,
        running: Arc<AtomicBool>,
        reaped: Arc<Mutex<bool>>,
        exit_code: Arc<Mutex<Option<i32>>>,
    }

    impl PtySession {

        pub fn spawn_command(
            command: &str,
            program: &OsStr,
            args: &[OsString],
            env_vars: &[(OsString, OsString)],
            cwd: PathBuf,
            cols: u16,
            rows: u16,
            owner_session_id: Option<String>,
        ) -> Result<Self, String> {
            if !cwd.is_dir() {
                return Err(format!("pty cwd is not a directory: {}", cwd.display()));
            }
            // Resolve program against child PATH before fork() so the child can call
            // async-signal-safe execve() without setenv/unsetenv or PATH search after fork().
            let resolved_program: OsString = {
                let p = Path::new(program);
                if p.components().count() > 1 {
                    program.to_os_string()
                } else {
                    let path_val = env_vars
                        .iter()
                        .rev()
                        .find(|(k, _)| k == OsStr::new("PATH"))
                        .map(|(_, v)| v.as_os_str())
                        .map(OsStr::to_os_string)
                        .or_else(|| std::env::var_os("PATH"));
                    path_val
                        .and_then(|pv| {
                            std::env::split_paths(&pv)
                                .map(|dir| dir.join(program))
                                .find(|cand| cand.is_file())
                                .map(|cand| cand.into_os_string())
                        })
                        .unwrap_or_else(|| program.to_os_string())
                }
            };
            let c_program = CString::new(resolved_program.as_bytes())
                .map_err(|_| "program contains NUL byte".to_string())?;
            let mut c_args: Vec<CString> = Vec::with_capacity(args.len() + 1);
            c_args.push(c_program.clone());
            for arg in args {
                c_args.push(
                    CString::new(arg.as_bytes())
                        .map_err(|_| "command argument contains NUL byte".to_string())?,
                );
            }
            let mut argv: Vec<*const libc::c_char> = c_args.iter().map(|s| s.as_ptr()).collect();
            argv.push(std::ptr::null());
            let c_cwd = CString::new(cwd.to_string_lossy().as_bytes())
                .map_err(|_| "cwd contains NUL byte".to_string())?;
            // Pre-build the full null-terminated envp before fork() (100% POSIX async-signal-safe).
            let mut c_envs: Vec<CString> = Vec::with_capacity(env_vars.len());
            for (k, v) in env_vars {
                let mut pair = Vec::with_capacity(k.as_bytes().len() + 1 + v.as_bytes().len());
                pair.extend_from_slice(k.as_bytes());
                pair.push(b'=');
                pair.extend_from_slice(v.as_bytes());
                if let Ok(cs) = CString::new(pair) {
                    c_envs.push(cs);
                }
            }
            let mut envp: Vec<*const libc::c_char> = c_envs.iter().map(|s| s.as_ptr()).collect();
            envp.push(std::ptr::null());

            let mut master_fd: libc::c_int = -1;
            let mut slave_fd: libc::c_int = -1;
            let mut ws = libc::winsize {
                ws_row: rows,
                ws_col: cols,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            let rc = unsafe {
                libc::openpty(
                    &mut master_fd,
                    &mut slave_fd,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &mut ws,
                )
            };
            if rc != 0 {
                return Err(format!(
                    "openpty failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            unsafe {
                libc::fcntl(master_fd, libc::F_SETFD, libc::FD_CLOEXEC);
                libc::fcntl(slave_fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }

            let fallback_max_fd = {
                let raw = unsafe { libc::sysconf(libc::_SC_OPEN_MAX) };
                if raw <= 0 {
                    4096
                } else {
                    raw.min(1_048_576) as libc::c_int
                }
            };
            let pid = unsafe { libc::fork() };
            if pid < 0 {
                unsafe {
                    libc::close(master_fd);
                    libc::close(slave_fd);
                }
                return Err(format!("fork failed: {}", std::io::Error::last_os_error()));
            }
            if pid == 0 {
                unsafe {
                    libc::close(master_fd);
                    libc::setsid();
                    libc::ioctl(slave_fd, libc::TIOCSCTTY as _, 0);
                    libc::dup2(slave_fd, 0);
                    libc::dup2(slave_fd, 1);
                    libc::dup2(slave_fd, 2);
                    // Close all inherited FDs >= 3 (including FDs > 4096) to avoid leaking sibling PTYs/pipes
                    close_inherited_fds_from(3, fallback_max_fd);
                    if libc::chdir(c_cwd.as_ptr()) != 0 {
                        libc::_exit(126);
                    }
                    libc::execve(c_program.as_ptr(), argv.as_ptr(), envp.as_ptr());
                    libc::_exit(127);
                }
            }

            unsafe {
                libc::close(slave_fd);
            }
            let master_read_fd = unsafe { libc::fcntl(master_fd, libc::F_DUPFD_CLOEXEC, 0) };
            if master_read_fd < 0 {
                unsafe {
                    libc::close(master_fd);
                    libc::kill(pid, libc::SIGKILL);
                }
                let mut st = 0;
                waitpid_eintr(pid, &mut st);
                return Err("fcntl(master_fd, F_DUPFD_CLOEXEC) failed".into());
            }

            let mut reader = unsafe { File::from_raw_fd(master_read_fd) };
            let writer = unsafe { File::from_raw_fd(master_fd) };

            let parser = Arc::new(Mutex::new(ScreenState {
                parser: vt100::Parser::new(rows, cols, 200),
                rendered: None,
            }));
            let output_log = Arc::new(Mutex::new(PtyOutputLog::default()));
            let running = Arc::new(AtomicBool::new(true));
            let reaped = Arc::new(Mutex::new(false));
            let exit_code = Arc::new(Mutex::new(None));
            let started_at_ms = now_ms();
            let ended_at_ms = Arc::new(Mutex::new(None));

            let p_bg = Arc::clone(&parser);
            let log_bg = Arc::clone(&output_log);
            let run_bg = Arc::clone(&running);
            let reaped_bg = Arc::clone(&reaped);
            let ec_bg = Arc::clone(&exit_code);
            let ended_bg = Arc::clone(&ended_at_ms);
            thread::spawn(move || {
                let mut buf = [0u8; 4096];
                loop {
                    let n = match reader.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => n,
                        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                    };
                    if let Ok(mut p) = p_bg.lock() {
                        p.parser.process(&buf[..n]);
                        p.rendered = None;
                    }
                    if let Ok(mut log) = log_bg.lock() {
                        log.append(&buf[..n]);
                    }
                }
                if let Ok(mut log) = log_bg.lock() {
                    log.flush_pending();
                }
                // Reap under `reaped_bg` lock using WNOHANG so `close()` can never race
                // between `waitpid` and `reaped = true` and signal a recycled PID.
                while !try_reap_pid_locked(pid, &reaped_bg, &ec_bg, &ended_bg, &run_bg) {
                    thread::sleep(Duration::from_millis(10));
                }
            });

            Ok(Self {
                command: command.to_string(),
                cwd,
                started_at_ms,
                ended_at_ms,
                owner_session_id,
                pid,
                master_writer: Mutex::new(writer),
                parser,
                output_log,
                size: Mutex::new(PtySize {
                    rows,
                    cols,
                    pixel_width: 0,
                    pixel_height: 0,
                }),
                running,
                reaped,
                exit_code,
            })
        }

        pub fn size(&self) -> PtySize {
            *self.size.lock().unwrap()
        }

        pub fn resize(&self, new_size: PtySize) -> Result<(), String> {
            let ws = libc::winsize {
                ws_row: new_size.rows,
                ws_col: new_size.cols,
                ws_xpixel: new_size.pixel_width,
                ws_ypixel: new_size.pixel_height,
            };
            let w = self.master_writer.lock().unwrap();
            let rc = unsafe { libc::ioctl(w.as_raw_fd(), libc::TIOCSWINSZ as _, &ws) };
            drop(w);
            if rc != 0 {
                return Err(format!(
                    "TIOCSWINSZ resize failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            if let Ok(mut p) = self.parser.lock() {
                p.parser.set_size(new_size.rows, new_size.cols);
                p.rendered = None;
            }
            *self.size.lock().unwrap() = new_size;
            Ok(())
        }

        pub fn write_input(&self, data: &str) -> Result<(), String> {
            let mut w = self.master_writer.lock().unwrap();
            w.write_all(data.as_bytes())
                .and_then(|_| w.flush())
                .map_err(|e| format!("pty write failed: {e}"))
        }

        pub fn wait_yield(&self, yield_ms: u64, cancel: Option<&AtomicBool>) {
            let deadline = Instant::now() + Duration::from_millis(yield_ms.clamp(20, 30_000));
            while Instant::now() < deadline && self.is_running() {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }

        pub fn screen_text(&self) -> String {
            let mut p = self.parser.lock().unwrap();
            if let Some(rendered) = &p.rendered {
                return rendered.clone();
            }
            let raw = p.parser.screen().contents();
            // Trim trailing blank rows to keep PTY context compact
            let mut lines: Vec<&str> = raw.lines().map(str::trim_end).collect();
            while lines.last().is_some_and(|l| l.is_empty()) {
                lines.pop();
            }
            let text = lines.join("\n");
            p.rendered = Some(text.clone());
            text
        }

        pub fn read_log(&self, offset: Option<usize>, max_bytes: usize) -> Value {
            let mut log = self.output_log.lock().unwrap();
            log.read_slice(offset, max_bytes)
        }

        pub fn is_running(&self) -> bool {
            self.running.load(Ordering::SeqCst)
        }

        pub fn exit_code(&self) -> Option<i32> {
            *self.exit_code.lock().unwrap()
        }

        pub fn ended_at_ms(&self) -> Option<i64> {
            *self.ended_at_ms.lock().unwrap()
        }

        fn try_reap_locked(&self, reaped: &mut bool) -> bool {
            try_reap_pid_inner(self.pid, reaped, &self.exit_code, &self.ended_at_ms, &self.running)
        }

        fn signal_and_wait(&self, sig: libc::c_int, wait: Duration) -> bool {
            {
                let mut reaped = self.reaped.lock().unwrap();
                if self.try_reap_locked(&mut reaped) || !self.is_running() {
                    return true;
                }
                unsafe {
                    libc::kill(-self.pid, sig);
                    libc::kill(self.pid, sig);
                }
            }
            let deadline = Instant::now() + wait;
            while Instant::now() < deadline {
                if self.try_reap_locked(&mut self.reaped.lock().unwrap()) || !self.is_running() {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            false
        }

        pub fn close(&self) {
            if !self.signal_and_wait(libc::SIGTERM, Duration::from_millis(50)) {
                self.signal_and_wait(libc::SIGKILL, Duration::from_millis(500));
            }
        }
    }

    fn try_reap_pid_locked(
        pid: libc::pid_t,
        reaped: &Mutex<bool>,
        exit_code: &Mutex<Option<i32>>,
        ended_at_ms: &Mutex<Option<i64>>,
        running: &AtomicBool,
    ) -> bool {
        try_reap_pid_inner(pid, &mut reaped.lock().unwrap(), exit_code, ended_at_ms, running)
    }

    fn try_reap_pid_inner(
        pid: libc::pid_t,
        reaped: &mut bool,
        exit_code: &Mutex<Option<i32>>,
        ended_at_ms: &Mutex<Option<i64>>,
        running: &AtomicBool,
    ) -> bool {
        if *reaped {
            return true;
        }
        let mut status: libc::c_int = 0;
        let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        if rc == pid {
            *reaped = true;
            let code = if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { -1 };
            *exit_code.lock().unwrap() = Some(code);
            *ended_at_ms.lock().unwrap() = Some(now_ms());
            running.store(false, Ordering::SeqCst);
            true
        } else if rc < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            *reaped = true;
            exit_code.lock().unwrap().get_or_insert(-1);
            ended_at_ms.lock().unwrap().get_or_insert_with(now_ms);
            running.store(false, Ordering::SeqCst);
            true
        } else {
            false
        }
    }

    impl Drop for PtySession {
        fn drop(&mut self) {
            self.close();
        }
    }
}

#[cfg(unix)]
fn build_pty_exec_command(
    command: &str,
    workspace_root: &Path,
    cwd: &Path,
    sandbox_mode: SandboxMode,
    profile: PermissionProfile,
    network_allowed: bool,
    session_id: Option<&str>,
) -> Result<(OsString, Vec<OsString>, Vec<(OsString, OsString)>), String> {
    use crate::runtime_manager::{RuntimeEnvironmentSpec, RuntimeManager};
    let effective_mode = match sandbox_mode {
        SandboxMode::Auto => SandboxMode::from_env(),
        other => other,
    };
    let require_sandbox = match effective_mode {
        SandboxMode::Disabled => {
            if !network_allowed {
                return Err(
                    "pty_exec cannot enforce network isolation when sandbox is disabled; use bash instead"
                        .into(),
                );
            }
            false
        }
        SandboxMode::Required => true,
        SandboxMode::Auto => profile != PermissionProfile::AllowAll || !network_allowed,
    };

    let (prepared, writable) = if require_sandbox {
        RuntimeManager::prepare_sandboxed(session_id)?
    } else {
        (RuntimeManager::prepare(&RuntimeEnvironmentSpec::user_environment())?, Vec::new())
    };

    let mut env_map: BTreeMap<OsString, OsString> = std::env::vars_os()
        .filter(|(k, _)| {
            let ks = k.to_string_lossy();
            !crate::browser::is_sensitive_env_key(&ks)
                && !ks.starts_with("NOLA_")
                && !prepared.env_remove.iter().any(|r| r.as_str() == ks.as_ref())
        })
        .collect();
    for (k, v) in &prepared.env_set {
        env_map.insert(OsString::from(k), OsString::from(v));
    }

    let (program, args) = if !require_sandbox {
        (
            OsString::from("/bin/bash"),
            vec![OsString::from("-lc"), OsString::from(command)],
        )
    } else {
        // Always pass SandboxMode::Required so pty_exec fails closed if no OS sandbox backend
        // is available rather than silently running unsandboxed in Cautious mode.
        let cmd = crate::sandbox::build_shell_command_with_env_root(
            command,
            workspace_root,
            cwd,
            SandboxMode::Required,
            profile,
            network_allowed,
            &writable,
        )?;
        for (k, v) in cmd.get_envs() {
            match v {
                Some(val) => { env_map.insert(k.to_os_string(), val.to_os_string()); }
                None => { env_map.remove(k); }
            }
        }
        (
            cmd.get_program().to_os_string(),
            cmd.get_args().map(|a| a.to_os_string()).collect(),
        )
    };

    let current_tmp = env_map
        .get(OsStr::new("TMPDIR"))
        .map(|v| v.to_string_lossy().into_owned())
        .unwrap_or_default();
    let current_path = Path::new(&current_tmp);
    let safe_tmp = !current_tmp.is_empty()
        && (current_path.starts_with("/tmp")
            || current_path.starts_with("/private/tmp")
            || current_path.starts_with("/var/folders")
            || current_path.starts_with("/private/var/folders")
            || writable.iter().any(|w| current_path.starts_with(w)));
    if !safe_tmp {
        env_map.insert(OsString::from("TMPDIR"), OsString::from("/tmp"));
    }

    Ok((program, args, env_map.into_iter().collect()))
}

/// Unified interactive PTY tool (`exec`, `write`, `read`, `screenshot`, `resize`, `list`, `close`).
pub struct PtyExecTool;

impl ToolHandler for PtyExecTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "pty_exec".into(),
                description: "Run and interact with persistent VT100 PTY terminal sessions (action: exec|write|read|screenshot|resize|list|close) for interactive CLIs, REPLs, TUIs, and SSH.".into(),
                parameters: serde_json::json!({
                    "type": "object",
                    "properties": {
                        "action": { "type": "string", "enum": ["exec", "write", "read", "screenshot", "resize", "list", "close"], "description": "Default 'exec'" },
                        "command": { "type": "string", "description": "Command to start (for action=exec)" },
                        "session_id": { "type": "string", "description": "Target PTY session id (for write/read/screenshot/resize/close)" },
                        "input": { "type": "string", "description": "Keystrokes/text to send (for action=write, e.g. 'ls\\n')" },
                        "cwd": { "type": "string" },
                        "cols": { "type": "integer", "description": "Terminal columns (default 120; used by exec and resize)" },
                        "rows": { "type": "integer", "description": "Terminal rows (default 36; used by exec and resize)" },
                        "offset": { "type": "integer", "description": "Optional non-destructive byte offset into the PTY output log" },
                        "max_bytes": { "type": "integer", "description": "Maximum bytes to return from the PTY output log (default 8192)" },
                        "yield_ms": { "type": "integer", "description": "Wait ms before capturing VT100 screen (default 500)" },
                        "require_escalated": { "type": "boolean", "description": "Request running outside the workspace OS sandbox (triggers user approval)" }
                    }
                }),
            },
            tier: ToolTier::Deferred,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        #[cfg(not(unix))]
        {
            let _ = (ctx, args);
            return ToolExecutionResult::err_structured(
                "unsupported_platform",
                "PTY sessions require Unix",
                None,
            );
        }
        #[cfg(unix)]
        {
            let action = args
                .get("action")
                .and_then(|v| v.as_str())
                .unwrap_or("exec");
            let offset = args
                .get("offset")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);
            let max_bytes = args
                .get("max_bytes")
                .and_then(|v| v.as_u64())
                .unwrap_or(DEFAULT_READ_MAX_BYTES as u64) as usize;
            // The engine supplies the owner through ToolContext, never through model arguments.
            let owner = (!ctx.session_id.trim().is_empty()).then_some(ctx.session_id.as_str());
            let get_owned = |args: &Value| -> Result<(String, Arc<unix_pty::PtySession>), ToolExecutionResult> {
                let Some(id) = args.get("session_id").and_then(Value::as_str) else {
                    return Err(ToolExecutionResult::err_structured("missing_param", "missing 'session_id'", None));
                };
                let session = ctx.pty.sessions.lock().unwrap().get(id).cloned();
                match session {
                    Some(s) if s.owner_session_id.as_deref() == owner => Ok((id.to_string(), s)),
                    _ => Err(ToolExecutionResult::err_structured("not_found", format!("unknown PTY '{id}'"), None)),
                }
            };
            match action {
                "list" => {
                    let list: Vec<_> = ctx.pty.list_session_infos().into_iter()
                        .filter(|session| session.owner_session_id.as_deref() == owner)
                        .collect();
                    let count = list.len();
                    ToolExecutionResult::ok_structured(
                        json!({"count": count, "sessions": list}),
                        format!("Listed {count} PTY session(s)"),
                    )
                }
                "exec" => {
                    let Some(command) = args.get("command").and_then(|v| v.as_str()) else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "pty_exec action=exec requires 'command'",
                            None,
                        );
                    };
                    let cwd = args
                        .get("cwd")
                        .and_then(|v| v.as_str())
                        .map(|p| resolve_path(&ctx.workspace_root, p))
                        .unwrap_or_else(|| ctx.workspace_root.clone());
                    if ctx.permission_profile != PermissionProfile::AllowAll
                        && !path_within_workspace(&ctx.workspace_root, &cwd)
                    {
                        return ToolExecutionResult::err_structured(
                            "workspace_escape",
                            format!("pty cwd '{}' escapes workspace boundary", cwd.display()),
                            None,
                        );
                    }
                    let (exec_program, exec_args, exec_envs) = match build_pty_exec_command(
                        command,
                        &ctx.workspace_root,
                        &cwd,
                        ctx.sandbox_mode,
                        ctx.permission_profile,
                        ctx.network_allowed,
                        owner,
                    ) {
                        Ok(triple) => triple,
                        Err(err) => {
                            return ToolExecutionResult::err_structured(
                                "sandbox_required",
                                err,
                                None,
                            );
                        }
                    };
                    struct PtySlotGuard<'a> {
                        mgr: &'a PtyManager,
                        active: bool,
                    }
                    impl Drop for PtySlotGuard<'_> {
                        fn drop(&mut self) {
                            if self.active {
                                self.mgr.reserved_slots.fetch_sub(1, Ordering::SeqCst);
                            }
                        }
                    }

                    let mut slot_guard = {
                        let guard = ctx.pty.sessions.lock().unwrap();
                        let running_count = guard.values().filter(|s| s.is_running()).count();
                        if running_count + ctx.pty.reserved_slots.load(Ordering::SeqCst)
                            >= MAX_PTY_SESSIONS
                        {
                            return ToolExecutionResult::err_structured(
                                "pty_limit",
                                format!(
                                    "maximum {MAX_PTY_SESSIONS} concurrent running PTY sessions reached"
                                ),
                                None,
                            );
                        }
                        ctx.pty.reserved_slots.fetch_add(1, Ordering::SeqCst);
                        PtySlotGuard {
                            mgr: &ctx.pty,
                            active: true,
                        }
                    };
                    let cols = args
                        .get("cols")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(DEFAULT_COLS as u64)
                        .clamp(20, 300) as u16;
                    let rows = args
                        .get("rows")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(DEFAULT_ROWS as u64)
                        .clamp(5, 120) as u16;
                    let yield_ms = args.get("yield_ms").and_then(|v| v.as_u64()).unwrap_or(500);
                    if ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                        return ToolExecutionResult::err_structured("cancelled", "pty_exec cancelled", None);
                    }
                    let owner_session_id = owner.map(str::to_owned);
                    match unix_pty::PtySession::spawn_command(
                        command,
                        &exec_program,
                        &exec_args,
                        &exec_envs,
                        cwd,
                        cols,
                        rows,
                        owner_session_id,
                    ) {
                        Ok(session) => {
                            let session = Arc::new(session);
                            let id = ctx.pty.alloc_id();
                            {
                                let mut guard = ctx.pty.sessions.lock().unwrap();
                                guard.insert(id.clone(), Arc::clone(&session));
                                PtyManager::prune_exited_locked(&mut guard);
                                slot_guard.active = false;
                                ctx.pty.reserved_slots.fetch_sub(1, Ordering::SeqCst);
                            }
                            session.wait_yield(yield_ms, ctx.cancel.as_deref());
                            if ctx.cancel.as_ref().is_some_and(|c| c.load(Ordering::Relaxed)) {
                                let removed = ctx.pty.sessions.lock().unwrap().remove(&id);
                                if let Some(s) = removed {
                                    s.close();
                                } else {
                                    session.close();
                                }
                                return ToolExecutionResult::err_structured(
                                    "cancelled",
                                    "pty_exec cancelled during execution",
                                    None,
                                );
                            }
                            let screen = session.screen_text();
                            let log_slice = session.read_log(offset, max_bytes);
                            let running = session.is_running();
                            let exit_code = session.exit_code();
                            if !running {
                                let mut guard = ctx.pty.sessions.lock().unwrap();
                                PtyManager::prune_exited_locked(&mut guard);
                            }
                            ToolExecutionResult::ok_structured(
                                json!({
                                    "session_id": id,
                                    "command": command,
                                    "started_at_ms": session.started_at_ms,
                                    "running": running,
                                    "exit_code": exit_code,
                                    "cols": cols,
                                    "rows": rows,
                                    "screen": screen,
                                    "delta": log_slice["content"],
                                    "offset": log_slice["offset"],
                                    "next_offset": log_slice["next_offset"],
                                    "total_bytes": log_slice["total_bytes"],
                                    "has_more": log_slice["has_more"]
                                }),
                                format!("Started PTY {id} (running={running})"),
                            )
                        }
                        Err(e) => ToolExecutionResult::err_structured("pty_spawn_error", e, None),
                    }
                }
                "write" => {
                    let (id, session) = match get_owned(&args) {
                        Ok(v) => v,
                        Err(e) => return e,
                    };
                    let input = args.get("input").and_then(Value::as_str).unwrap_or("");
                    let yield_ms = args.get("yield_ms").and_then(Value::as_u64).unwrap_or(300);
                    if let Err(e) = session.write_input(input) {
                        return ToolExecutionResult::err_structured("pty_write_error", e, None);
                    }
                    session.wait_yield(yield_ms, ctx.cancel.as_deref());
                    let log_slice = session.read_log(offset, max_bytes);
                    ToolExecutionResult::ok_structured(
                        json!({
                            "session_id": id,
                            "running": session.is_running(),
                            "exit_code": session.exit_code(),
                            "screen": session.screen_text(),
                            "delta": log_slice["content"],
                            "offset": log_slice["offset"],
                            "next_offset": log_slice["next_offset"],
                            "total_bytes": log_slice["total_bytes"],
                            "has_more": log_slice["has_more"]
                        }),
                        format!("Sent input to PTY {id}"),
                    )
                }
                "read" => {
                    let (id, session) = match get_owned(&args) {
                        Ok(v) => v,
                        Err(e) => return e,
                    };
                    let log_slice = session.read_log(offset, max_bytes);
                    ToolExecutionResult::ok_structured(
                        json!({
                            "session_id": id,
                            "running": session.is_running(),
                            "exit_code": session.exit_code(),
                            "content": log_slice["content"],
                            "offset": log_slice["offset"],
                            "bytes_returned": log_slice["bytes_returned"],
                            "next_offset": log_slice["next_offset"],
                            "base_offset": log_slice["base_offset"],
                            "total_bytes": log_slice["total_bytes"],
                            "has_more": log_slice["has_more"]
                        }),
                        format!("Read {} bytes from PTY {id} output log", log_slice["bytes_returned"]),
                    )
                }
                "resize" => {
                    let (id, session) = match get_owned(&args) {
                        Ok(v) => v,
                        Err(e) => return e,
                    };
                    let Some(cols_raw) = args.get("cols").and_then(Value::as_u64) else {
                        return ToolExecutionResult::err_structured("missing_param", "pty_exec action=resize requires 'cols'", None);
                    };
                    let Some(rows_raw) = args.get("rows").and_then(Value::as_u64) else {
                        return ToolExecutionResult::err_structured("missing_param", "pty_exec action=resize requires 'rows'", None);
                    };
                    let cols = cols_raw.clamp(20, 300) as u16;
                    let rows = rows_raw.clamp(5, 120) as u16;
                    match session.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 }) {
                        Ok(()) => ToolExecutionResult::ok_structured(
                            json!({
                                "session_id": id, "resized": true, "cols": cols, "rows": rows,
                                "running": session.is_running(), "screen": session.screen_text()
                            }),
                            format!("Resized PTY {id} to {cols}x{rows}"),
                        ),
                        Err(e) => ToolExecutionResult::err_structured("pty_resize_error", e, None),
                    }
                }
                "screenshot" => {
                    let (id, session) = match get_owned(&args) {
                        Ok(v) => v,
                        Err(e) => return e,
                    };
                    let sz = session.size();
                    let mut payload = json!({
                        "session_id": id, "running": session.is_running(), "exit_code": session.exit_code(),
                        "cols": sz.cols, "rows": sz.rows, "screen": session.screen_text()
                    });
                    if offset.is_some() {
                        payload["output"] = session.read_log(offset, max_bytes);
                    }
                    ToolExecutionResult::ok_structured(payload, format!("Captured VT100 screen of PTY {id}"))
                }
                "close" => {
                    let (id, _) = match get_owned(&args) {
                        Ok(v) => v,
                        Err(e) => return e,
                    };
                    // Never wait for a child to exit while holding the manager lock.
                    let removed = ctx.pty.sessions.lock().unwrap().remove(&id);
                    if let Some(session) = removed {
                        session.close();
                        ToolExecutionResult::ok_structured(json!({"session_id": id, "closed": true}), format!("Closed PTY {id}"))
                    } else {
                        ToolExecutionResult::err_structured("not_found", format!("unknown PTY '{id}'"), None)
                    }
                }
                other => ToolExecutionResult::err_structured(
                    "invalid_action",
                    format!("unsupported pty_exec action '{other}'"),
                    None,
                ),
            }
        }
    }
}
