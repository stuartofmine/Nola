// SPDX-License-Identifier: Apache-2.0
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
            if let Ok(mut guard) = self.sessions.lock() {
                for (_, s) in std::mem::take(&mut *guard) {
                    s.close();
                }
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
        let mut exited: Vec<(i64, i64, u64, String)> = sessions
            .iter()
            .filter(|(_, s)| !s.is_running())
            .map(|(id, s)| {
                let ended = s.ended_at_ms().unwrap_or(s.started_at_ms);
                let seq = id
                    .strip_prefix("pty_")
                    .and_then(|n| n.parse::<u64>().ok())
                    .unwrap_or(u64::MAX);
                (ended, s.started_at_ms, seq, id.clone())
            })
            .collect();
        if exited.len() <= MAX_RETAINED_EXITED_PTY_SESSIONS {
            return;
        }
        exited.sort_unstable_by(|a, b| {
            a.0.cmp(&b.0)
                .then_with(|| a.1.cmp(&b.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| a.3.cmp(&b.3))
        });
        let to_evict = exited.len() - MAX_RETAINED_EXITED_PTY_SESSIONS;
        for (_, _, _, id) in exited.into_iter().take(to_evict) {
            sessions.remove(&id);
        }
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

    unsafe fn parse_nonneg_fd(mut ptr: *const u8) -> Option<libc::c_int> {
        let first = *ptr;
        if !first.is_ascii_digit() {
            return None;
        }
        let mut val: i64 = 0;
        loop {
            let b = *ptr;
            if b == 0 {
                break;
            }
            if !b.is_ascii_digit() {
                return None;
            }
            val = val.checked_mul(10)?.checked_add((b - b'0') as i64)?;
            if val > libc::c_int::MAX as i64 {
                return None;
            }
            ptr = ptr.add(1);
        }
        Some(val as libc::c_int)
    }

    unsafe fn close_inherited_fds_from(min_fd: libc::c_int, fallback_max_fd: libc::c_int) {
        #[cfg(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        ))]
        const FD_DIR: &[u8] = b"/dev/fd\0";
        #[cfg(not(any(
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd"
        )))]
        const FD_DIR: &[u8] = b"/proc/self/fd\0";

        let mut used_dir = false;
        for _ in 0..1024 {
            let dir = libc::opendir(FD_DIR.as_ptr() as *const libc::c_char);
            if dir.is_null() {
                break;
            }
            used_dir = true;
            let dir_fd = libc::dirfd(dir);
            let mut batch = [0 as libc::c_int; 256];
            let mut count = 0usize;
            loop {
                let entry = libc::readdir(dir);
                if entry.is_null() {
                    break;
                }
                let name_ptr = (*entry).d_name.as_ptr() as *const u8;
                if let Some(fd) = parse_nonneg_fd(name_ptr) {
                    if fd >= min_fd && fd != dir_fd {
                        batch[count] = fd;
                        count += 1;
                        if count == batch.len() {
                            break;
                        }
                    }
                }
            }
            libc::closedir(dir);
            if count == 0 {
                return;
            }
            for &fd in &batch[..count] {
                libc::close(fd);
            }
        }
        if !used_dir {
            for fd in min_fd..fallback_max_fd {
                libc::close(fd);
            }
        }
    }

    pub struct PtySession {
        pub command: String,
        pub cwd: PathBuf,
        pub started_at_ms: i64,
        ended_at_ms: Arc<Mutex<Option<i64>>>,
        pub owner_session_id: Option<String>,
        pid: libc::pid_t,
        master_writer: Mutex<File>,
        parser: Arc<Mutex<vt100::Parser>>,
        output_log: Arc<Mutex<PtyOutputLog>>,
        size: Mutex<PtySize>,
        running: Arc<AtomicBool>,
        reaped: Arc<Mutex<bool>>,
        exit_code: Arc<Mutex<Option<i32>>>,
    }

    impl PtySession {
        #[cfg(test)]
        pub fn spawn(
            command: &str,
            cwd: PathBuf,
            cols: u16,
            rows: u16,
            owner_session_id: Option<String>,
        ) -> Result<Self, String> {
            let args = [OsString::from("-lc"), OsString::from(command)];
            Self::spawn_command(
                command,
                OsStr::new("/bin/bash"),
                &args,
                cwd,
                cols,
                rows,
                owner_session_id,
            )
        }

        pub fn spawn_command(
            command: &str,
            program: &OsStr,
            args: &[OsString],
            cwd: PathBuf,
            cols: u16,
            rows: u16,
            owner_session_id: Option<String>,
        ) -> Result<Self, String> {
            if !cwd.is_dir() {
                return Err(format!("pty cwd is not a directory: {}", cwd.display()));
            }
            let c_program = CString::new(program.as_bytes())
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
                    libc::execvp(c_program.as_ptr(), argv.as_ptr());
                    libc::_exit(127);
                }
            }

            unsafe {
                libc::close(slave_fd);
            }
            let master_read_fd = unsafe { libc::dup(master_fd) };
            if master_read_fd < 0 {
                unsafe {
                    libc::close(master_fd);
                    libc::kill(pid, libc::SIGKILL);
                }
                let mut st = 0;
                waitpid_eintr(pid, &mut st);
                return Err("dup(master_fd) failed".into());
            }
            unsafe {
                libc::fcntl(master_read_fd, libc::F_SETFD, libc::FD_CLOEXEC);
            }

            let mut reader = unsafe { File::from_raw_fd(master_read_fd) };
            let writer = unsafe { File::from_raw_fd(master_fd) };

            let parser = Arc::new(Mutex::new(vt100::Parser::new(rows, cols, 200)));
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
                while let Ok(n) = reader.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    if let Ok(mut p) = p_bg.lock() {
                        p.process(&buf[..n]);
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
                loop {
                    let mut status: libc::c_int = 0;
                    let done = {
                        let mut r_guard = reaped_bg.lock().unwrap();
                        if *r_guard {
                            true
                        } else {
                            let rc = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
                            if rc == pid {
                                *r_guard = true;
                                let code = if libc::WIFEXITED(status) {
                                    libc::WEXITSTATUS(status)
                                } else {
                                    -1
                                };
                                *ec_bg.lock().unwrap() = Some(code);
                                *ended_bg.lock().unwrap() = Some(now_ms());
                                run_bg.store(false, Ordering::SeqCst);
                                true
                            } else if rc < 0 {
                                let err = std::io::Error::last_os_error().raw_os_error();
                                if err == Some(libc::EINTR) {
                                    false
                                } else {
                                    *r_guard = true;
                                    let mut ec = ec_bg.lock().unwrap();
                                    if ec.is_none() {
                                        *ec = Some(-1);
                                    }
                                    let mut ended = ended_bg.lock().unwrap();
                                    if ended.is_none() {
                                        *ended = Some(now_ms());
                                    }
                                    run_bg.store(false, Ordering::SeqCst);
                                    true
                                }
                            } else {
                                false
                            }
                        }
                    };
                    if done {
                        break;
                    }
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
                p.set_size(new_size.rows, new_size.cols);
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
            let p = self.parser.lock().unwrap();
            let raw = p.screen().contents();
            // Trim trailing blank rows to keep PTY context compact
            let mut lines: Vec<&str> = raw.lines().map(str::trim_end).collect();
            while lines.last().is_some_and(|l| l.is_empty()) {
                lines.pop();
            }
            lines.join("\n")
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

        #[cfg(test)]
        pub fn pid_for_test(&self) -> libc::pid_t {
            self.pid
        }

        #[cfg(test)]
        pub fn is_reaped_for_test(&self) -> bool {
            *self.reaped.lock().unwrap()
        }

        fn try_reap_locked(&self, reaped: &mut bool) -> bool {
            if *reaped {
                return true;
            }
            let mut status: libc::c_int = 0;
            let rc = unsafe { libc::waitpid(self.pid, &mut status, libc::WNOHANG) };
            if rc == self.pid {
                *reaped = true;
                let code = if libc::WIFEXITED(status) {
                    libc::WEXITSTATUS(status)
                } else {
                    -1
                };
                *self.exit_code.lock().unwrap() = Some(code);
                *self.ended_at_ms.lock().unwrap() = Some(now_ms());
                self.running.store(false, Ordering::SeqCst);
                true
            } else if rc < 0
                && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)
            {
                *reaped = true;
                let mut ec = self.exit_code.lock().unwrap();
                if ec.is_none() {
                    *ec = Some(-1);
                }
                let mut ended = self.ended_at_ms.lock().unwrap();
                if ended.is_none() {
                    *ended = Some(now_ms());
                }
                self.running.store(false, Ordering::SeqCst);
                true
            } else {
                false
            }
        }

        pub fn close(&self) {
            {
                let mut reaped = self.reaped.lock().unwrap();
                if self.try_reap_locked(&mut reaped) || !self.is_running() {
                    return;
                }
                unsafe {
                    libc::kill(-self.pid, libc::SIGTERM);
                    libc::kill(self.pid, libc::SIGTERM);
                }
            }
            let term_deadline = Instant::now() + Duration::from_millis(50);
            while Instant::now() < term_deadline {
                {
                    let mut reaped = self.reaped.lock().unwrap();
                    if self.try_reap_locked(&mut reaped) || !self.is_running() {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            {
                let mut reaped = self.reaped.lock().unwrap();
                if self.try_reap_locked(&mut reaped) || !self.is_running() {
                    return;
                }
                unsafe {
                    libc::kill(-self.pid, libc::SIGKILL);
                    libc::kill(self.pid, libc::SIGKILL);
                }
            }
            let kill_deadline = Instant::now() + Duration::from_millis(500);
            while Instant::now() < kill_deadline {
                {
                    let mut reaped = self.reaped.lock().unwrap();
                    if self.try_reap_locked(&mut reaped) || !self.is_running() {
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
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
) -> Result<(OsString, Vec<OsString>), String> {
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

    if !require_sandbox {
        return Ok((
            OsString::from("/bin/bash"),
            vec![OsString::from("-lc"), OsString::from(command)],
        ));
    }

    // Always pass SandboxMode::Required so pty_exec fails closed if no OS sandbox backend
    // is available rather than silently running unsandboxed in Cautious mode.
    let cmd = crate::sandbox::build_shell_command(
        command,
        workspace_root,
        cwd,
        SandboxMode::Required,
        profile,
        network_allowed,
    )?;
    let program = cmd.get_program().to_os_string();
    let args = cmd.get_args().map(|a| a.to_os_string()).collect();
    Ok((program, args))
}

/// Unified interactive PTY tool (`exec`, `write`, `read`, `screenshot`, `resize`, `list`, `close`).
pub struct PtyExecTool;

impl ToolHandler for PtyExecTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "pty_exec".into(),
                description: "Run and interact with persistent VT100 PTY terminal sessions (action: exec|write|read|screenshot|resize|list|close) for interactive CLIs, REPLs, TUIs, and SSH.".into(),
                parameters: json!({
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
            if !matches!(action, "exec" | "list") {
                if let Some(id) = args.get("session_id").and_then(Value::as_str) {
                    let sessions = ctx.pty.sessions.lock().unwrap();
                    if !sessions.get(id).is_some_and(|s| s.owner_session_id.as_deref() == owner) {
                        return ToolExecutionResult::err_structured("not_found", format!("unknown PTY '{id}'"), None);
                    }
                }
            }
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
                    let (exec_program, exec_args) = match build_pty_exec_command(
                        command,
                        &ctx.workspace_root,
                        &cwd,
                        ctx.sandbox_mode,
                        ctx.permission_profile,
                        ctx.network_allowed,
                    ) {
                        Ok(pair) => pair,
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
                    let owner_session_id = owner.map(str::to_owned);
                    match unix_pty::PtySession::spawn_command(
                        command,
                        &exec_program,
                        &exec_args,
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
                    let Some(id) = args.get("session_id").and_then(|v| v.as_str()) else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "missing 'session_id'",
                            None,
                        );
                    };
                    let input = args.get("input").and_then(|v| v.as_str()).unwrap_or("");
                    let yield_ms = args.get("yield_ms").and_then(|v| v.as_u64()).unwrap_or(300);
                    let session = ctx.pty.sessions.lock().unwrap().get(id).cloned();
                    let Some(session) = session else {
                        return ToolExecutionResult::err_structured(
                            "not_found",
                            format!("unknown PTY '{id}'"),
                            None,
                        );
                    };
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
                    let Some(id) = args.get("session_id").and_then(|v| v.as_str()) else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "missing 'session_id'",
                            None,
                        );
                    };
                    let session = ctx.pty.sessions.lock().unwrap().get(id).cloned();
                    let Some(session) = session else {
                        return ToolExecutionResult::err_structured(
                            "not_found",
                            format!("unknown PTY '{id}'"),
                            None,
                        );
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
                        format!(
                            "Read {} bytes from PTY {id} output log",
                            log_slice["bytes_returned"]
                        ),
                    )
                }
                "resize" => {
                    let Some(id) = args.get("session_id").and_then(|v| v.as_str()) else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "missing 'session_id'",
                            None,
                        );
                    };
                    let Some(cols_raw) = args.get("cols").and_then(|v| v.as_u64()) else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "pty_exec action=resize requires 'cols'",
                            None,
                        );
                    };
                    let Some(rows_raw) = args.get("rows").and_then(|v| v.as_u64()) else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "pty_exec action=resize requires 'rows'",
                            None,
                        );
                    };
                    let cols = cols_raw.clamp(20, 300) as u16;
                    let rows = rows_raw.clamp(5, 120) as u16;
                    let session = ctx.pty.sessions.lock().unwrap().get(id).cloned();
                    let Some(session) = session else {
                        return ToolExecutionResult::err_structured(
                            "not_found",
                            format!("unknown PTY '{id}'"),
                            None,
                        );
                    };
                    match session.resize(PtySize {
                        rows,
                        cols,
                        pixel_width: 0,
                        pixel_height: 0,
                    }) {
                        Ok(()) => ToolExecutionResult::ok_structured(
                            json!({
                                "session_id": id,
                                "resized": true,
                                "cols": cols,
                                "rows": rows,
                                "running": session.is_running(),
                                "screen": session.screen_text()
                            }),
                            format!("Resized PTY {id} to {cols}x{rows}"),
                        ),
                        Err(e) => ToolExecutionResult::err_structured("pty_resize_error", e, None),
                    }
                }
                "screenshot" => {
                    let Some(id) = args.get("session_id").and_then(|v| v.as_str()) else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "missing 'session_id'",
                            None,
                        );
                    };
                    let session = ctx.pty.sessions.lock().unwrap().get(id).cloned();
                    let Some(session) = session else {
                        return ToolExecutionResult::err_structured(
                            "not_found",
                            format!("unknown PTY '{id}'"),
                            None,
                        );
                    };
                    let sz = session.size();
                    let mut payload = json!({
                        "session_id": id,
                        "running": session.is_running(),
                        "exit_code": session.exit_code(),
                        "cols": sz.cols,
                        "rows": sz.rows,
                        "screen": session.screen_text()
                    });
                    if offset.is_some() {
                        let log_slice = session.read_log(offset, max_bytes);
                        payload["output"] = log_slice;
                    }
                    ToolExecutionResult::ok_structured(
                        payload,
                        format!("Captured VT100 screen of PTY {id}"),
                    )
                }
                "close" => {
                    let Some(id) = args.get("session_id").and_then(|v| v.as_str()) else {
                        return ToolExecutionResult::err_structured(
                            "missing_param",
                            "missing 'session_id'",
                            None,
                        );
                    };
                    if let Some(session) = ctx.pty.sessions.lock().unwrap().remove(id) {
                        session.close();
                        ToolExecutionResult::ok_structured(
                            json!({"session_id": id, "closed": true}),
                            format!("Closed PTY {id}"),
                        )
                    } else {
                        ToolExecutionResult::err_structured(
                            "not_found",
                            format!("unknown PTY '{id}'"),
                            None,
                        )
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn pty_output_log_buffers_split_multibyte_utf8_across_chunks() {
        let sample = "你好世界🚀\n";
        let bytes = sample.as_bytes();
        let mut log = unix_pty::PtyOutputLog::default();
        // Feed 1 byte at a time to force split UTF-8 sequences at every boundary.
        for chunk in bytes.chunks(1) {
            log.append(chunk);
        }
        log.flush_pending();
        let slice = log.read_slice(Some(0), 1024);
        assert_eq!(slice["content"].as_str(), Some(sample));
    }

    #[test]
    fn pty_wait_yield_breaks_immediately_on_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let session =
            unix_pty::PtySession::spawn("sleep 5", dir.path().to_path_buf(), 80, 24, None).unwrap();
        let cancel = AtomicBool::new(true);
        let started = std::time::Instant::now();
        session.wait_yield(5_000, Some(&cancel));
        assert!(started.elapsed() < std::time::Duration::from_millis(500));
        session.close();
    }

    #[test]
    fn pty_list_sessions_exposes_command_started_at_ms_and_owner_session() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path()).with_session_id("conv_pty_owner");
        let tool = PtyExecTool;
        let res = tool.execute(
            &ctx,
            json!({
                "action": "exec",
                "command": "sleep 2",
                "yield_ms": 50
            }),
        );
        assert!(!res.is_error, "pty exec failed: {:?}", res.payload);
        let infos = ctx.pty.list_session_infos();
        assert_eq!(infos.len(), 1);
        assert_eq!(infos[0].command, "sleep 2");
        assert!(infos[0].started_at_ms > 0);
        assert_eq!(infos[0].owner_session_id.as_deref(), Some("conv_pty_owner"));

        let listed = ctx.pty.list_sessions();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0]["command"], json!("sleep 2"));
        assert!(listed[0]["started_at_ms"].as_i64().unwrap_or(0) > 0);
        let mut other = ToolContext::new(dir.path()).with_session_id("other");
        other.pty = Arc::clone(&ctx.pty);
        let foreign = PtyExecTool.execute(&other, json!({"action":"list"}));
        assert_eq!(foreign.payload.to_model_value()["count"], 0);
        let forbidden = PtyExecTool.execute(&other, json!({"action":"close","session_id":infos[0].session_id}));
        assert!(forbidden.is_error);
        ctx.pty.close_for_conversation("other");
        assert_eq!(ctx.pty.list_sessions().len(), 1);
        ctx.pty.close_all();
    }

    #[test]
    fn stress_concurrent_pty_coding_harnesses_metadata_io_and_isolated_close() {
        use std::collections::HashSet;
        use std::sync::Barrier;
        use std::thread;

        let dir = tempfile::tempdir().unwrap();
        let base_ctx = ToolContext::new(dir.path());
        let harness_count = 4usize;
        let barrier = Arc::new(Barrier::new(harness_count));

        // Spawn 4 real concurrent OS PTY processes from 4 threads simultaneously with distinct owner_session_id.
        let mut handles = Vec::with_capacity(harness_count);
        for i in 1..=harness_count {
            let ctx = base_ctx
                .clone()
                .with_session_id(format!("conv_harness_{i}"));
            let b = Arc::clone(&barrier);
            handles.push(thread::spawn(move || {
                let tool = PtyExecTool;
                let cmd = format!("sh -c 'echo HARNESS_{i}; sleep 20'");
                b.wait();
                let res = tool.execute(
                    &ctx,
                    json!({
                        "action": "exec",
                        "command": cmd,
                        "yield_ms": 250
                    }),
                );
                assert!(
                    !res.is_error,
                    "concurrent PTY exec #{i} failed: {:?}",
                    res.payload
                );
                let payload = res.payload.to_model_value();
                let sid = payload
                    .get("session_id")
                    .and_then(|v| v.as_str())
                    .expect("session_id must be present")
                    .to_string();
                (i, sid, cmd)
            }));
        }

        let mut spawned = Vec::with_capacity(harness_count);
        for h in handles {
            spawned.push(h.join().unwrap());
        }
        spawned.sort_by_key(|(i, _, _)| *i);

        // Snapshot underlying Arc<PtySession> handles so we can verify running==false and OS PID reaping.
        let raw_sessions: Vec<(usize, String, Arc<unix_pty::PtySession>)> = {
            let guard = base_ctx.pty.sessions.lock().unwrap();
            spawned
                .iter()
                .map(|(i, sid, _)| (*i, sid.clone(), Arc::clone(guard.get(sid).unwrap())))
                .collect()
        };

        // Verify list_session_infos() returns all 4 running with distinct command, started_at_ms > 0, and owner_session_id.
        let infos = base_ctx.pty.list_session_infos();
        assert_eq!(infos.len(), harness_count);
        let mut commands = HashSet::new();
        let mut owners = HashSet::new();
        for info in &infos {
            assert!(
                info.running,
                "PTY {} should be running",
                info.session_id
            );
            assert!(
                info.started_at_ms > 0,
                "PTY {} should have started_at_ms > 0",
                info.session_id
            );
            assert!(commands.insert(info.command.clone()));
            let owner = info
                .owner_session_id
                .clone()
                .expect("owner_session_id must be populated");
            assert!(owners.insert(owner));
        }
        assert_eq!(commands.len(), harness_count);
        assert_eq!(owners.len(), harness_count);

        // Verify real I/O: wait briefly until all 4 PTYs have emitted their HARNESS_i banner.
        let tool = PtyExecTool;
        let io_deadline = Instant::now() + Duration::from_secs(5);
        for (i, sid, _) in &spawned {
            let expected = format!("HARNESS_{i}");
            loop {
                let read_res = tool.execute(
                    &base_ctx.clone().with_session_id(format!("conv_harness_{i}")),
                    json!({
                        "action": "read",
                        "session_id": sid,
                        "offset": 0,
                        "max_bytes": 4096
                    }),
                );
                assert!(!read_res.is_error);
                let read_payload = read_res.payload.to_model_value();
                let content = read_payload
                    .get("content")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if content.contains(&expected) {
                    break;
                }
                assert!(
                    Instant::now() < io_deadline,
                    "timed out waiting for {expected} in PTY {sid} output (got: {content:?})"
                );
                thread::sleep(Duration::from_millis(20));
            }
        }

        // Close 1 specific PTY session (HARNESS_1) and verify isolated termination.
        let (victim_index, victim_sid, victim_session) = &raw_sessions[0];
        assert!(tool.execute(&base_ctx, json!({"action":"close", "session_id":victim_sid})).is_error);
        let close_res = tool.execute(
            &base_ctx.clone().with_session_id(format!("conv_harness_{victim_index}")),
            json!({
                "action": "close",
                "session_id": victim_sid
            }),
        );
        assert!(!close_res.is_error, "closing victim PTY failed: {:?}", close_res.payload);
        assert!(
            !victim_session.is_running(),
            "closed victim PTY must report running == false immediately after close"
        );
        assert!(
            victim_session.ended_at_ms().is_some(),
            "closed victim PTY must have ended_at_ms recorded"
        );

        // Verify the other 3 PTYs remain alive and readable.
        let remaining_infos = base_ctx.pty.list_session_infos();
        assert_eq!(remaining_infos.len(), harness_count - 1);
        for info in &remaining_infos {
            assert_ne!(&info.session_id, victim_sid);
            assert!(
                info.running,
                "surviving PTY {} must remain running",
                info.session_id
            );
        }
        for (i, sid, _) in &spawned[1..] {
            let read_res = tool.execute(
                &base_ctx.clone().with_session_id(format!("conv_harness_{i}")),
                json!({
                    "action": "read",
                    "session_id": sid,
                    "offset": 0,
                    "max_bytes": 4096
                }),
            );
            assert!(!read_res.is_error);
            let payload = read_res.payload.to_model_value();
            assert_eq!(payload["running"], json!(true));
            assert!(
                payload["content"]
                    .as_str()
                    .unwrap_or("")
                    .contains(&format!("HARNESS_{i}"))
            );
        }

        // Close all remaining PTYs and verify all 4 are reaped cleanly with zero zombies!
        base_ctx.pty.close_all();
        assert!(base_ctx.pty.list_session_infos().is_empty());

        for (_, sid, session) in &raw_sessions {
            assert!(
                !session.is_running(),
                "PTY {sid} must report running == false after close_all()"
            );
            assert!(
                session.ended_at_ms().is_some(),
                "PTY {sid} must have ended_at_ms after close_all()"
            );
            assert!(
                session.is_reaped_for_test(),
                "PTY {sid} must be reaped after close_all()"
            );
            let pid = session.pid_for_test();
            // On Unix, kill(pid, 0) succeeds (0) for zombies and live processes, and fails with
            // ESRCH only once the child is fully reaped and removed from the process table.
            let rc = unsafe { libc::kill(pid, 0) };
            let errno = std::io::Error::last_os_error().raw_os_error();
            assert!(
                rc != 0 && errno == Some(libc::ESRCH),
                "PTY {sid} pid={pid} still present or zombie (kill rc={rc}, errno={errno:?})"
            );
        }
    }

    #[test]
    fn pty_manager_prunes_oldest_exited_sessions_when_cap_exceeded() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = ToolContext::new(dir.path());
        let tool = PtyExecTool;

        // Start 1 long-running PTY that must NEVER be evicted by exited-session pruning.
        let live_res = tool.execute(
            &ctx,
            json!({
                "action": "exec",
                "command": "read -r keep_open",
                "yield_ms": 50
            }),
        );
        assert!(!live_res.is_error, "live pty exec failed: {:?}", live_res.payload);
        let live_id = live_res.payload.to_model_value()["session_id"]
            .as_str()
            .unwrap()
            .to_string();

        // Run MAX_RETAINED_EXITED_PTY_SESSIONS + 4 short-lived commands to exceed the exited cap.
        let total_exited = MAX_RETAINED_EXITED_PTY_SESSIONS + 4;
        let mut exited_ids = Vec::with_capacity(total_exited);
        for i in 0..total_exited {
            let res = tool.execute(
                &ctx,
                json!({
                    "action": "exec",
                    "command": format!("echo done_{i}"),
                    "yield_ms": 300
                }),
            );
            assert!(!res.is_error, "short pty #{i} failed: {:?}", res.payload);
            let sid = res.payload.to_model_value()["session_id"]
                .as_str()
                .unwrap()
                .to_string();
            // Ensure the process has exited before spawning the next one so timestamps are ordered.
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                let running = ctx
                    .pty
                    .sessions
                    .lock()
                    .unwrap()
                    .get(&sid)
                    .map(|s| s.is_running())
                    .unwrap_or(false);
                if !running {
                    break;
                }
                assert!(Instant::now() < deadline, "short pty {sid} did not exit");
                std::thread::sleep(Duration::from_millis(10));
            }
            exited_ids.push(sid);
        }

        // Trigger one final prune check via list_session_infos after ensuring pruning ran.
        {
            let mut guard = ctx.pty.sessions.lock().unwrap();
            PtyManager::prune_exited_locked(&mut guard);
        }

        let infos = ctx.pty.list_session_infos();
        let live_infos: Vec<_> = infos.iter().filter(|i| i.running).collect();
        let exited_infos: Vec<_> = infos.iter().filter(|i| !i.running).collect();

        assert_eq!(live_infos.len(), 1, "running PTY must be preserved");
        assert_eq!(live_infos[0].session_id, live_id);
        assert_eq!(
            exited_infos.len(),
            MAX_RETAINED_EXITED_PTY_SESSIONS,
            "exited PTY count must be capped at MAX_RETAINED_EXITED_PTY_SESSIONS"
        );

        let retained_exited_ids: std::collections::HashSet<&str> = exited_infos
            .iter()
            .map(|i| i.session_id.as_str())
            .collect();
        for old_id in &exited_ids[..4] {
            assert!(
                !retained_exited_ids.contains(old_id.as_str()),
                "oldest exited PTY {old_id} should have been evicted"
            );
        }
        for recent_id in &exited_ids[4..] {
            assert!(
                retained_exited_ids.contains(recent_id.as_str()),
                "recent exited PTY {recent_id} should be retained"
            );
        }

        ctx.pty.close_all();
    }

    #[test]
    fn pty_exec_enforces_os_sandbox_under_auto_cautious_and_refuses_unsandboxed_network_isolation() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();

        // 1. Disabled sandbox + network_allowed=false must fail closed.
        let mut ctx_disabled_no_net = ToolContext::new(ws);
        ctx_disabled_no_net.sandbox_mode = SandboxMode::Disabled;
        ctx_disabled_no_net.network_allowed = false;
        let denied = PtyExecTool.execute(
            &ctx_disabled_no_net,
            json!({"action": "exec", "command": "echo nope"}),
        );
        assert!(denied.is_error);
        assert_eq!(denied.payload.to_model_value()["error"], "sandbox_required");

        // 2. Auto + AllowAll + network_allowed=true runs unsandboxed /bin/bash.
        let (prog_allow, _) = build_pty_exec_command(
            "echo ok",
            ws,
            ws,
            SandboxMode::Auto,
            PermissionProfile::AllowAll,
            true,
        )
        .unwrap();
        assert_eq!(prog_allow, OsString::from("/bin/bash"));

        // 3. Auto + Cautious + network_allowed=true MUST wrap in OS sandbox (or fail closed if unavailable).
        let res = build_pty_exec_command(
            "echo ok",
            ws,
            ws,
            SandboxMode::Auto,
            PermissionProfile::Cautious,
            true,
        );
        #[cfg(target_os = "macos")]
        if crate::sandbox::probe_seatbelt_available() {
            let (prog, args) = res.expect("Seatbelt should wrap pty_exec on macOS");
            assert_eq!(prog, OsString::from("/usr/bin/sandbox-exec"));
            assert!(args.iter().any(|a| a == "-p"));

            // End-to-end: default ToolContext (Auto + Cautious + network_allowed=true) must block
            // writes to .git/hooks and Nola daemon sockets in /tmp.
            std::fs::create_dir_all(ws.join(".git/hooks")).unwrap();
            let hook_path = ws.join(".git/hooks/pre-commit");
            let ctx = ToolContext::new(ws);
            let exec_res = PtyExecTool.execute(
                &ctx,
                json!({
                    "action": "exec",
                    "command": format!("touch '{}' ; echo DONE", hook_path.display()),
                    "yield_ms": 1500
                }),
            );
            assert!(!exec_res.is_error, "pty_exec failed: {:?}", exec_res.payload);
            assert!(
                !hook_path.exists(),
                "pty_exec under Auto+Cautious must not bypass Seatbelt and write .git/hooks/pre-commit"
            );
            ctx.pty.close_all();
        } else {
            assert!(
                res.is_err(),
                "pty_exec must fail closed in Auto+Cautious when Seatbelt is unavailable"
            );
        }

        #[cfg(target_os = "linux")]
        if crate::sandbox::probe_bwrap_available() {
            let (prog, _) = res.expect("bwrap should wrap pty_exec on Linux");
            assert_eq!(prog, OsString::from("bwrap"));
        } else {
            assert!(
                res.is_err(),
                "pty_exec must fail closed in Auto+Cautious when bwrap is unavailable"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn p1_28_pty_closes_inherited_fds_above_4096() {
        let dir = tempfile::tempdir().unwrap();
        let mut rlim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        let max_nofile = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut rlim) } == 0 {
            rlim.rlim_cur as libc::c_int
        } else {
            256
        };
        let target_fd: libc::c_int = if max_nofile > 4200 {
            4105
        } else {
            (max_nofile - 10).max(20)
        };

        let mut pipe_fds = [0 as libc::c_int; 2];
        assert_eq!(unsafe { libc::pipe(pipe_fds.as_mut_ptr()) }, 0);
        let duped = unsafe { libc::dup2(pipe_fds[0], target_fd) };
        unsafe {
            libc::close(pipe_fds[0]);
            libc::close(pipe_fds[1]);
        }
        assert_eq!(duped, target_fd);
        // Explicitly clear FD_CLOEXEC so the child would inherit target_fd unless pty closes it!
        unsafe {
            libc::fcntl(target_fd, libc::F_SETFD, 0);
        }

        let check_cmd = format!(
            "if [ -e /dev/fd/{target_fd} ] || [ -e /proc/self/fd/{target_fd} ]; then echo LEAKED; else echo CLEAN; fi"
        );
        let sess = super::unix_pty::PtySession::spawn(
            &check_cmd,
            dir.path().to_path_buf(),
            80,
            24,
            None,
        )
        .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while sess.is_running() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let out = sess.screen_text();
        unsafe {
            libc::close(target_fd);
        }
        assert!(
            out.contains("CLEAN") && !out.contains("LEAKED"),
            "expected inherited FD {target_fd} to be closed in PTY child, got output: {out:?}"
        );
    }
}
