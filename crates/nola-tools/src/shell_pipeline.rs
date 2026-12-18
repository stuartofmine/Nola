// SPDX-License-Identifier: Apache-2.0
//! Unified `ShellExecutionPipeline` (`bash` + `bash_control`):
//! - Capability-probed `bwrap` sandbox (auto-disables in containers lacking userns).
//! - Foreground execution with timeout + process-group clean termination.
//! - Background job management (`status` / `wait` / `stop`) returning full incremental stdout/stderr.
//! - `output_artifacts` pre/post SHA-256 hashing -> authoritative `VersionTransition` effects!
//! - `validation_snapshot` ignoring `.git`, `__pycache__`, `target`, `node_modules`, `.venv`.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use nola_types::{
    sha256_hex, CapabilityDomain, ContentVersion, ResourceEffect, ResourceOperation,
    ToolExecutionResult, ToolSchema, ToolSpec, ToolTier, VersionTransition,
};
use serde_json::{json, Value};

use crate::file_pipeline::{path_within_workspace, resolve_path};
#[cfg(unix)]
use crate::process_util::child_exited_without_reap;
use crate::process_util::{
    configure_process_group, finish_pipe_readers, kill_process_group,
    prune_exited_entries,
};
use crate::sandbox::build_shell_command;
use crate::{ToolContext, ToolHandler};

const MAX_CAPTURED_BYTES: usize = 256 * 1024;
const FOREGROUND_HEAD_BYTES: usize = 64 * 1024;
const FOREGROUND_TAIL_BYTES: usize = 192 * 1024;
const MAX_SPOOL_BYTES: usize = 32 * 1024 * 1024;
const MAX_RETAINED_EXITED_JOBS: usize = 32;

/// Head+Tail bounded pipe accumulator + full-output spool file when output exceeds 256 KiB
/// so huge build/test logs NEVER permanently destroy middle bytes before `OutputStore` sees them!
#[derive(Default)]
struct HeadTailCapture {
    head: Vec<u8>,
    tail: VecDeque<u8>,
    total_bytes: usize,
    spool_file: Option<tempfile::NamedTempFile>,
    spool_written: usize,
    spool_failed: bool,
}

impl HeadTailCapture {
    fn ensure_spool(&mut self) {
        if self.spool_file.is_some() || self.spool_failed {
            return;
        }
        match tempfile::Builder::new()
            .prefix("nola-bash-spool-")
            .tempfile()
        {
            Ok(mut tmp) => {
                let mut written = 0usize;
                let file = tmp.as_file_mut();
                if file.write_all(&self.head).is_ok() {
                    written += self.head.len();
                }
                let (s1, s2) = self.tail.as_slices();
                if !s1.is_empty() && file.write_all(s1).is_ok() {
                    written += s1.len();
                }
                if !s2.is_empty() && file.write_all(s2).is_ok() {
                    written += s2.len();
                }
                self.spool_written = written;
                self.spool_file = Some(tmp);
            }
            Err(_) => {
                self.spool_failed = true;
            }
        }
    }

    fn push(&mut self, data: &[u8]) {
        let prev_total = self.total_bytes;
        self.total_bytes = self.total_bytes.saturating_add(data.len());

        // Start spooling full output to disk as soon as we cross the 256 KiB inline threshold
        if self.spool_file.is_none() && self.total_bytes > MAX_CAPTURED_BYTES {
            self.ensure_spool();
            // Flush current data chunk if ensure_spool only wrote prior head+tail
            if let Some(f) = self.spool_file.as_mut() {
                let rem = MAX_SPOOL_BYTES.saturating_sub(self.spool_written);
                let to_write = data.len().min(rem);
                if to_write > 0 && f.as_file_mut().write_all(&data[..to_write]).is_ok() {
                    self.spool_written += to_write;
                }
            }
        } else if let Some(f) = self.spool_file.as_mut() {
            let rem = MAX_SPOOL_BYTES.saturating_sub(self.spool_written);
            let to_write = data.len().min(rem);
            if to_write > 0 && f.as_file_mut().write_all(&data[..to_write]).is_ok() {
                self.spool_written += to_write;
            }
        }
        let _ = prev_total;

        let head_rem = FOREGROUND_HEAD_BYTES.saturating_sub(self.head.len());
        let to_head = data.len().min(head_rem);
        if to_head > 0 {
            self.head.extend_from_slice(&data[..to_head]);
        }
        let rest = &data[to_head..];
        if !rest.is_empty() {
            if rest.len() >= FOREGROUND_TAIL_BYTES {
                self.tail.clear();
                self.tail
                    .extend(&rest[rest.len() - FOREGROUND_TAIL_BYTES..]);
            } else {
                let overflow =
                    (self.tail.len() + rest.len()).saturating_sub(FOREGROUND_TAIL_BYTES);
                if overflow > 0 {
                    self.tail.drain(..overflow);
                }
                self.tail.extend(rest);
            }
        }
    }

    fn into_preview_and_full(mut self) -> (String, usize, Option<String>) {
        let kept = self.head.len() + self.tail.len();
        let omitted = self.total_bytes.saturating_sub(kept);
        let head_s = strip_ansi(&String::from_utf8_lossy(&self.head));
        let preview = if self.tail.is_empty() {
            head_s
        } else {
            let tail_vec: Vec<u8> = std::mem::take(&mut self.tail).into_iter().collect();
            let tail_s = strip_ansi(&String::from_utf8_lossy(&tail_vec));
            if omitted == 0 {
                format!("{head_s}{tail_s}")
            } else {
                format!("{head_s}\n... [{omitted} bytes omitted in middle] ...\n{tail_s}")
            }
        };

        let full_text = if let Some(mut tmp) = self.spool_file.take() {
            let f = tmp.as_file_mut();
            let _ = f.flush();
            if f.seek(SeekFrom::Start(0)).is_ok() {
                let mut raw = Vec::new();
                if f.read_to_end(&mut raw).is_ok() {
                    Some(strip_ansi(&String::from_utf8_lossy(&raw)))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        // `NamedTempFile` auto-removes the spool file on drop.
        (preview, omitted, full_text)
    }
}

/// Strip ANSI CSI/OSC escape sequences so colored test/compiler logs stay compact and clean.
pub fn strip_ansi(input: &str) -> String {
    if !input.contains('\x1b') {
        return input.to_string();
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    // CSI sequence: ESC [ ... final byte 0x40..=0x7E
                    i += 2;
                    while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    continue;
                }
                b']' => {
                    // OSC sequence: ESC ] ... BEL or ESC \
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                _ => {
                    i += 2;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn drain_head_tail(reader: &mut dyn Read, target: &Mutex<HeadTailCapture>) {
    let mut chunk = [0u8; 4096];
    while let Ok(n) = reader.read(&mut chunk) {
        if n == 0 {
            break;
        }
        if let Ok(mut cap) = target.lock() {
            cap.push(&chunk[..n]);
        }
    }
}

const SHELL_KILL_GRACE: Duration = Duration::from_millis(150);

fn kill_shell_group(child: &mut Child) {
    kill_process_group(child, SHELL_KILL_GRACE);
}

fn read_workspace_regular_artifact(workspace_root: &Path, path: &Path) -> Option<Vec<u8>> {
    if !path_within_workspace(workspace_root, path) {
        return None;
    }
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    fs::read(path).ok()
}

fn looks_like_interactive_prompt(chunk: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(chunk);
    let last_line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())?;
    let lower = last_line.to_ascii_lowercase();
    let is_prompt = lower.ends_with("password:")
        || lower.contains("passphrase for")
        || lower.contains("[y/n]")
        || lower.contains("(y/n)")
        || lower.contains("[yes/no]")
        || lower.contains("press enter")
        || lower.contains("press any key")
        || lower.contains("are you sure")
        || lower.contains("enter verification code")
        || lower.contains("paste this code")
        || lower.contains("continue? (y");
    if is_prompt {
        let clipped: String = last_line.chars().take(160).collect();
        Some(clipped)
    } else {
        None
    }
}

#[cfg(unix)]
fn parse_ps_cputime_centisecs(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (days, rest) = match trimmed.split_once('-') {
        Some((d, r)) => (d.parse::<u64>().ok()?, r),
        None => (0, trimmed),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let (hours, mins, sec_str) = match parts.as_slice() {
        [m, s] => (0u64, m.parse::<u64>().ok()?, *s),
        [h, m, s] => (h.parse::<u64>().ok()?, m.parse::<u64>().ok()?, *s),
        _ => return None,
    };
    let (secs, centis) = match sec_str.split_once('.') {
        Some((s, frac)) => {
            let cs = match frac.len() {
                0 => 0,
                1 => frac.parse::<u64>().ok()? * 10,
                _ => frac[..2].parse::<u64>().ok()?,
            };
            (s.parse::<u64>().ok()?, cs)
        }
        None => (sec_str.parse::<u64>().ok()?, 0),
    };
    let total_secs = days
        .saturating_mul(86_400)
        .saturating_add(hours.saturating_mul(3_600))
        .saturating_add(mins.saturating_mul(60))
        .saturating_add(secs);
    Some(total_secs.saturating_mul(100).saturating_add(centis))
}

#[cfg(unix)]
fn sample_process_group_cpu_centisecs(pgid: u32) -> Option<u64> {
    if pgid == 0 {
        return None;
    }
    let out = std::process::Command::new("ps")
        .args(["-o", "time=", "-g", &pgid.to_string()])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let mut sum = 0u64;
    let mut any = false;
    for line in stdout.lines() {
        if let Some(cs) = parse_ps_cputime_centisecs(line) {
            sum = sum.saturating_add(cs);
            any = true;
        }
    }
    any.then_some(sum)
}

#[cfg(not(unix))]
fn sample_process_group_cpu_centisecs(_pgid: u32) -> Option<u64> {
    None
}

fn bump_signal(sig: &(Mutex<u64>, Condvar)) {
    let mut g = sig.0.lock().unwrap();
    *g = g.wrapping_add(1);
    sig.1.notify_all();
}

fn drain_pipe_with_activity(
    reader: &mut dyn Read,
    target: &Mutex<Vec<u8>>,
    last_output_at: &Mutex<Instant>,
    awaiting_input: &AtomicBool,
    awaiting_prompt: &Mutex<Option<String>>,
    done_signal: &(Mutex<bool>, Condvar),
    any_event: &(Mutex<u64>, Condvar),
    max_bytes: usize,
) {
    let mut chunk = [0u8; 4096];
    while let Ok(n) = reader.read(&mut chunk) {
        if n == 0 {
            break;
        }
        if let Ok(mut ts) = last_output_at.lock() {
            *ts = Instant::now();
        }
        if let Some(prompt_line) = looks_like_interactive_prompt(&chunk[..n]) {
            if let Ok(mut p) = awaiting_prompt.lock() {
                *p = Some(prompt_line);
            }
            awaiting_input.store(true, Ordering::SeqCst);
            done_signal.1.notify_all();
            bump_signal(any_event);
        } else if awaiting_input.swap(false, Ordering::SeqCst) {
            if let Ok(mut p) = awaiting_prompt.lock() {
                *p = None;
            }
        }
        if let Ok(mut buf) = target.lock() {
            if buf.len() < max_bytes {
                let take = (max_bytes - buf.len()).min(n);
                buf.extend_from_slice(&chunk[..take]);
            }
        }
    }
}

/// Event-driven completion notice pushed automatically when a background job exits.
#[derive(Debug, Clone)]
pub struct CompletedJobNotice {
    pub job_id: String,
    pub owner: String,
    pub command: String,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub stdout_tail: String,
    pub stderr_tail: String,
}

struct BackgroundJob {
    seq: u64,
    pid: u32,
    owner: String,
    command: String,
    started_at: Instant,
    expected_duration_secs: u64,
    child: Arc<Mutex<Child>>,
    stdout: Arc<Mutex<Vec<u8>>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    last_output_at: Arc<Mutex<Instant>>,
    awaiting_input: Arc<AtomicBool>,
    awaiting_prompt: Arc<Mutex<Option<String>>>,
    last_cpu_sample: Mutex<Option<u64>>,
    stdout_cursor: Mutex<usize>,
    stderr_cursor: Mutex<usize>,
    exit_code: Arc<Mutex<Option<i32>>>,
    done_signal: Arc<(Mutex<bool>, Condvar)>,
}

impl BackgroundJob {
    fn observed_exit_code(&self) -> Option<i32> {
        *self.exit_code.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Non-blocking check/reap of the child process. Never holds `self.child` across
    /// a blocking wait so `stop` / `close_for_conversation` / `Drop` can never deadlock.
    fn try_reap(&self) -> Option<i32> {
        if let Some(code) = self.observed_exit_code() {
            return Some(code);
        }
        let reaped = {
            let mut ch = self.child.lock().unwrap_or_else(|e| e.into_inner());
            ch.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1))
        };
        if let Some(code) = reaped {
            let mut ex = self.exit_code.lock().unwrap_or_else(|e| e.into_inner());
            let final_code = if let Some(existing) = *ex {
                existing
            } else {
                *ex = Some(code);
                code
            };
            drop(ex);
            let (lock, cvar) = &*self.done_signal;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cvar.notify_all();
            return Some(final_code);
        }
        None
    }

    fn is_awaiting_input(&self) -> bool {
        self.awaiting_input.load(Ordering::SeqCst)
    }

    /// Idempotent wait duration in milliseconds:
    /// - Before `expected_duration_secs` elapses: waits for the remaining predicted time (capped at 120s).
    /// - Once overdue: returns a fixed, bounded idempotent check window (`clamp(expected / 2, 15s, 60s)`).
    fn idempotent_wait_ms(&self) -> u64 {
        let elapsed_ms = self.started_at.elapsed().as_millis() as u64;
        let expected_ms = self.expected_duration_secs.saturating_mul(1_000);
        if elapsed_ms < expected_ms {
            (expected_ms - elapsed_ms).clamp(5_000, 120_000)
        } else {
            (expected_ms / 2).clamp(15_000, 60_000)
        }
    }

    fn sample_cpu_active(&self) -> Option<bool> {
        let current = sample_process_group_cpu_centisecs(self.pid)?;
        let mut prev = self.last_cpu_sample.lock().unwrap();
        let active = match *prev {
            Some(old) => current > old,
            None => current >= 10,
        };
        *prev = Some(current);
        Some(active)
    }

    fn health_status(&self, running: bool) -> (&'static str, u64, bool, Option<String>) {
        let elapsed_ms = self.started_at.elapsed().as_millis() as u64;
        let expected_ms = self.expected_duration_secs.saturating_mul(1_000);
        let overdue = elapsed_ms >= expected_ms;
        let idle_ms = self
            .last_output_at
            .lock()
            .map(|t| t.elapsed().as_millis() as u64)
            .unwrap_or(0);
        let prompt = self.awaiting_prompt.lock().ok().and_then(|p| p.clone());
        let health = if !running {
            "completed"
        } else if self.is_awaiting_input() {
            "awaiting_input"
        } else if idle_ms <= 15_000 {
            "active_progress"
        } else if idle_ms >= 30_000 {
            match self.sample_cpu_active() {
                Some(true) => "running_cpu_active",
                _ if overdue && idle_ms >= 60_000 => "suspected_stall",
                _ => "running_quiet",
            }
        } else {
            "running_quiet"
        };
        (health, idle_ms, overdue, prompt)
    }
}

/// Manages foreground and background shell processes cleanly (kills process groups on Drop).
#[derive(Default)]
pub struct ShellExecutionPipeline {
    jobs: Mutex<BTreeMap<String, Arc<BackgroundJob>>>,
    completed_notices: Arc<Mutex<Vec<CompletedJobNotice>>>,
    any_event: Arc<(Mutex<u64>, Condvar)>,
    next_id: Mutex<u64>,
}

impl Drop for ShellExecutionPipeline {
    fn drop(&mut self) {
        let jobs = self.jobs.lock().unwrap_or_else(|e| e.into_inner());
        for job in jobs.values() {
            let mut ch = job.child.lock().unwrap_or_else(|e| e.into_inner());
            kill_shell_group(&mut ch);
        }
    }
}

impl ShellExecutionPipeline {
    pub fn close_for_conversation(&self, owner: &str) {
        let jobs: Vec<_> = self.jobs.lock().unwrap().extract_if(.., |_, job| job.owner == owner)
            .map(|(_, job)| job).collect();
        for job in jobs {
            {
                let mut child = job.child.lock().unwrap();
                kill_shell_group(&mut child);
            }
            let mut exit = job.exit_code.lock().unwrap();
            if exit.is_none() {
                *exit = Some(-1);
            }
            drop(exit);
            let (lock, cvar) = &*job.done_signal;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        if let Ok(mut notices) = self.completed_notices.lock() {
            notices.retain(|n| n.owner != owner);
        }
    }

    /// Drain event-driven completion notices for `owner` so the agent loop can inject them
    /// automatically without requiring polling.
    pub fn drain_completed_notices(&self, owner: &str) -> Vec<CompletedJobNotice> {
        let Ok(mut notices) = self.completed_notices.lock() else {
            return Vec::new();
        };
        let mut mine = Vec::new();
        let mut keep = Vec::with_capacity(notices.len());
        for n in notices.drain(..) {
            if n.owner == owner {
                mine.push(n);
            } else {
                keep.push(n);
            }
        }
        *notices = keep;
        mine
    }

    pub fn list_jobs(&self) -> Vec<Value> {
        self.list_jobs_for(None)
    }

    pub(crate) fn list_jobs_for(&self, owner: Option<&str>) -> Vec<Value> {
        let Ok(guard) = self.jobs.lock() else {
            return Vec::new();
        };
        guard
            .iter()
            .filter(|(_, job)| owner.is_none_or(|owner| job.owner == owner))
            .map(|(id, job)| {
                let code = job.observed_exit_code();
                json!({
                    "job_id": id,
                    "command": job.command,
                    "running": code.is_none(),
                    "exit_code": code
                })
            })
            .collect()
    }

    fn prune_exited_locked(jobs: &mut BTreeMap<String, Arc<BackgroundJob>>) {
        Self::prune_exited_locked_with_limit(jobs, MAX_RETAINED_EXITED_JOBS);
    }

    fn prune_exited_locked_with_limit(
        jobs: &mut BTreeMap<String, Arc<BackgroundJob>>,
        max_retained: usize,
    ) {
        prune_exited_entries(jobs, max_retained, |_, job| {
            job.observed_exit_code().map(|_| job.seq)
        });
    }

    fn spawn_background(
        &self,
        mut cmd: std::process::Command,
        raw_command: &str,
        owner: &str,
        expected_duration_secs: u64,
    ) -> Result<String, String> {
        configure_process_group(&mut cmd);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn background command: {e}"))?;
        let pid = child.id();
        let started_at = Instant::now();
        let out_buf = Arc::new(Mutex::new(Vec::new()));
        let err_buf = Arc::new(Mutex::new(Vec::new()));
        let last_output_at = Arc::new(Mutex::new(started_at));
        let awaiting_input = Arc::new(AtomicBool::new(false));
        let awaiting_prompt = Arc::new(Mutex::new(None));
        let exit_code = Arc::new(Mutex::new(None));
        let done_signal = Arc::new((Mutex::new(false), Condvar::new()));

        let mut readers = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let buf = Arc::clone(&out_buf);
            let act = Arc::clone(&last_output_at);
            let ai = Arc::clone(&awaiting_input);
            let ap = Arc::clone(&awaiting_prompt);
            let ds = Arc::clone(&done_signal);
            let ae = Arc::clone(&self.any_event);
            readers.push(thread::spawn(move || {
                drain_pipe_with_activity(&mut stdout, &buf, &act, &ai, &ap, &ds, &ae, MAX_CAPTURED_BYTES)
            }));
        }
        if let Some(mut stderr) = child.stderr.take() {
            let buf = Arc::clone(&err_buf);
            let act = Arc::clone(&last_output_at);
            let ai = Arc::clone(&awaiting_input);
            let ap = Arc::clone(&awaiting_prompt);
            let ds = Arc::clone(&done_signal);
            let ae = Arc::clone(&self.any_event);
            readers.push(thread::spawn(move || {
                drain_pipe_with_activity(&mut stderr, &buf, &act, &ai, &ap, &ds, &ae, MAX_CAPTURED_BYTES)
            }));
        }

        let (seq, id) = {
            let mut n = self.next_id.lock().unwrap();
            *n += 1;
            (*n, format!("job_{}", *n))
        };
        let child_arc = Arc::new(Mutex::new(child));
        let job = Arc::new(BackgroundJob {
            seq,
            pid,
            command: raw_command.to_string(),
            owner: owner.to_owned(),
            started_at,
            expected_duration_secs: expected_duration_secs.clamp(5, 1800),
            child: Arc::clone(&child_arc),
            stdout: Arc::clone(&out_buf),
            stderr: Arc::clone(&err_buf),
            last_output_at,
            awaiting_input,
            awaiting_prompt,
            last_cpu_sample: Mutex::new(sample_process_group_cpu_centisecs(pid)),
            stdout_cursor: Mutex::new(0),
            stderr_cursor: Mutex::new(0),
            exit_code: Arc::clone(&exit_code),
            done_signal: Arc::clone(&done_signal),
        });
        let mut guard = self.jobs.lock().unwrap();
        guard.insert(id.clone(), job);
        Self::prune_exited_locked(&mut guard);
        drop(guard);

        // Non-blocking completion watcher: polls `try_wait` briefly without ever holding
        // `child_arc` across a blocking `wait()` (preventing deadlocks with `stop`/Drop),
        // and bounds pipe-drain grace after child exit (preventing hangs when a grandchild
        // inherits stdout/stderr FDs).
        let notices_w = Arc::clone(&self.completed_notices);
        let any_w = Arc::clone(&self.any_event);
        let id_w = id.clone();
        let owner_w = owner.to_owned();
        let cmd_w = raw_command.to_string();
        thread::spawn(move || {
            let code = loop {
                if let Some(existing) = *exit_code.lock().unwrap_or_else(|e| e.into_inner()) {
                    break existing;
                }
                let exited = {
                    let mut ch = child_arc.lock().unwrap_or_else(|e| e.into_inner());
                    match ch.try_wait() {
                        Ok(Some(status)) => Some(status.code().unwrap_or(-1)),
                        Ok(None) => None,
                        Err(_) => Some(-1),
                    }
                };
                if let Some(waited) = exited {
                    let mut ex = exit_code.lock().unwrap_or_else(|e| e.into_inner());
                    break if let Some(existing) = *ex {
                        existing
                    } else {
                        *ex = Some(waited);
                        waited
                    };
                }
                thread::sleep(Duration::from_millis(25));
            };
            // Give pipe readers a short grace window to flush final output bytes after exit,
            // without hanging forever if a detached grandchild kept stdout/stderr open.
            let drain_deadline = Instant::now() + Duration::from_millis(250);
            while !readers.iter().all(|r| r.is_finished()) && Instant::now() < drain_deadline {
                thread::sleep(Duration::from_millis(10));
            }
            for r in readers {
                if r.is_finished() {
                    let _ = r.join();
                }
            }
            let tail = |buf: &Mutex<Vec<u8>>| -> String {
                let guard = buf.lock().unwrap_or_else(|e| e.into_inner());
                let start = guard.len().saturating_sub(1200);
                String::from_utf8_lossy(&guard[start..]).into_owned()
            };
            if let Ok(mut notices) = notices_w.lock() {
                notices.push(CompletedJobNotice {
                    job_id: id_w,
                    owner: owner_w,
                    command: cmd_w,
                    exit_code: code,
                    duration_ms: started_at.elapsed().as_millis() as u64,
                    stdout_tail: tail(&out_buf),
                    stderr_tail: tail(&err_buf),
                });
                if notices.len() > 64 {
                    let drop_n = notices.len() - 64;
                    notices.drain(..drop_n);
                }
            }
            let (lock, cvar) = &*done_signal;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cvar.notify_all();
            bump_signal(&any_w);
        });

        Ok(id)
    }

    fn poll_job(
        &self,
        job_id: &str,
        owner: &str,
        wait_ms: Option<u64>,
        stop: bool,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<Value, String> {
        let job = self
            .jobs
            .lock()
            .unwrap()
            .get(job_id)
            .filter(|job| job.owner == owner)
            .cloned()
            .ok_or_else(|| format!("unknown background job '{job_id}'"))?;

        let effective_wait_ms = if stop {
            0
        } else {
            match wait_ms {
                Some(0) => 0,
                Some(w) => w.clamp(50, 300_000),
                None => job.idempotent_wait_ms(),
            }
        };

        let mut cancelled = false;
        if stop {
            {
                let mut ch = job.child.lock().unwrap_or_else(|e| e.into_inner());
                kill_shell_group(&mut ch);
            }
            *job.exit_code.lock().unwrap_or_else(|e| e.into_inner()) = Some(-1);
            let (lock, cvar) = &*job.done_signal;
            *lock.lock().unwrap_or_else(|e| e.into_inner()) = true;
            cvar.notify_all();
            bump_signal(&self.any_event);
        } else {
            let _ = job.try_reap();
            if effective_wait_ms > 0 {
                let deadline = Instant::now() + Duration::from_millis(effective_wait_ms);
                let (lock, cvar) = &*job.done_signal;
                let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
                while !*done && !job.is_awaiting_input() {
                    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                        cancelled = true;
                        break;
                    }
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        break;
                    }
                    let step = remaining.min(Duration::from_millis(200));
                    let (guard, _) = cvar
                        .wait_timeout(done, step)
                        .unwrap_or_else(|e| e.into_inner());
                    done = guard;
                }
            }
        }

        let exit_code = job.try_reap();
        let running = exit_code.is_none();
        if !running {
            if let Ok(mut notices) = self.completed_notices.lock() {
                notices.retain(|n| !(n.owner == owner && n.job_id == job_id));
            }
        }
        let (stdout_chunk, out_cursor) = read_incremental(&job.stdout, &job.stdout_cursor);
        let (stderr_chunk, err_cursor) = read_incremental(&job.stderr, &job.stderr_cursor);
        let (health, idle_ms, overdue, awaiting_prompt) = job.health_status(running);
        let next_wait_ms = if running {
            Some(job.idempotent_wait_ms())
        } else {
            None
        };

        let mut res = json!({
            "job_id": job_id,
            "running": running,
            "exit_code": exit_code,
            "elapsed_ms": job.started_at.elapsed().as_millis() as u64,
            "expected_duration_secs": job.expected_duration_secs,
            "overdue": overdue,
            "idle_ms": idle_ms,
            "health": health,
            "waited_ms": effective_wait_ms,
            "next_wait_ms": next_wait_ms,
            "stdout": stdout_chunk,
            "stderr": stderr_chunk,
            "stdout_cursor": out_cursor,
            "stderr_cursor": err_cursor,
        });
        if let Some(prompt_line) = awaiting_prompt {
            res["awaiting_prompt"] = json!(prompt_line);
        }
        if stop || cancelled {
            res["local_stop"] = json!(true);
        }
        if cancelled {
            res["cancelled"] = json!(true);
        }
        Ok(res)
    }

    fn wait_any_jobs(
        &self,
        requested_ids: &[String],
        owner: &str,
        wait_ms: Option<u64>,
        cancel: Option<&Arc<AtomicBool>>,
    ) -> Result<Value, String> {
        let watched: Vec<(String, Arc<BackgroundJob>)> = {
            let guard = self.jobs.lock().unwrap();
            if requested_ids.is_empty() {
                guard
                    .iter()
                    .filter(|(_, job)| job.owner == owner && job.observed_exit_code().is_none())
                    .map(|(id, job)| (id.clone(), Arc::clone(job)))
                    .collect()
            } else {
                let mut out = Vec::with_capacity(requested_ids.len());
                for id in requested_ids {
                    let job = guard
                        .get(id)
                        .filter(|j| j.owner == owner)
                        .cloned()
                        .ok_or_else(|| format!("unknown background job '{id}'"))?;
                    out.push((id.clone(), job));
                }
                out
            }
        };
        if watched.is_empty() {
            return Ok(json!({
                "triggered_job_ids": [],
                "jobs": [],
                "all_done": true,
                "waited_ms": 0
            }));
        }

        let is_triggered = |job: &BackgroundJob| -> bool {
            job.observed_exit_code().is_some() || job.is_awaiting_input()
        };

        let effective_wait_ms = wait_ms
            .map(|w| w.clamp(50, 300_000))
            .unwrap_or_else(|| {
                watched
                    .iter()
                    .filter(|(_, j)| !is_triggered(j))
                    .map(|(_, j)| j.idempotent_wait_ms())
                    .min()
                    .unwrap_or(0)
            });

        let wait_start = Instant::now();
        let mut cancelled = false;
        if effective_wait_ms > 0 && !watched.iter().any(|(_, j)| is_triggered(j)) {
            let deadline = wait_start + Duration::from_millis(effective_wait_ms);
            let (lock, cvar) = &*self.any_event;
            let mut gen = lock.lock().unwrap();
            while !watched.iter().any(|(_, j)| is_triggered(j)) {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    cancelled = true;
                    break;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    break;
                }
                let step = remaining.min(Duration::from_millis(200));
                let (next_gen, _) = cvar.wait_timeout(gen, step).unwrap();
                gen = next_gen;
            }
        }

        let mut triggered_ids = Vec::new();
        let mut job_views = Vec::with_capacity(watched.len());
        let mut all_done = true;
        for (id, job) in &watched {
            let exit_code = job.observed_exit_code();
            let running = exit_code.is_none();
            if running {
                all_done = false;
            } else if let Ok(mut notices) = self.completed_notices.lock() {
                notices.retain(|n| !(n.owner == owner && n.job_id == *id));
            }
            if is_triggered(job) {
                triggered_ids.push(id.clone());
            }
            let (stdout_chunk, out_cursor) = read_incremental(&job.stdout, &job.stdout_cursor);
            let (stderr_chunk, err_cursor) = read_incremental(&job.stderr, &job.stderr_cursor);
            let (health, idle_ms, overdue, awaiting_prompt) = job.health_status(running);
            let mut entry = json!({
                "job_id": id,
                "running": running,
                "exit_code": exit_code,
                "elapsed_ms": job.started_at.elapsed().as_millis() as u64,
                "expected_duration_secs": job.expected_duration_secs,
                "overdue": overdue,
                "idle_ms": idle_ms,
                "health": health,
                "next_wait_ms": if running { Some(job.idempotent_wait_ms()) } else { None },
                "stdout": stdout_chunk,
                "stderr": stderr_chunk,
                "stdout_cursor": out_cursor,
                "stderr_cursor": err_cursor,
            });
            if let Some(prompt_line) = awaiting_prompt {
                entry["awaiting_prompt"] = json!(prompt_line);
            }
            job_views.push(entry);
        }

        let mut res = json!({
            "triggered_job_ids": triggered_ids,
            "jobs": job_views,
            "all_done": all_done,
            "waited_ms": wait_start.elapsed().as_millis() as u64,
        });
        if cancelled {
            res["cancelled"] = json!(true);
            res["local_stop"] = json!(true);
        }
        Ok(res)
    }
}

fn read_incremental(buf: &Mutex<Vec<u8>>, cursor: &Mutex<usize>) -> (String, usize) {
    let bytes = buf.lock().unwrap();
    let mut cur = cursor.lock().unwrap();
    let start = (*cur).min(bytes.len());
    let text = String::from_utf8_lossy(&bytes[start..]).into_owned();
    *cur = bytes.len();
    (text, *cur)
}

/// Deterministic workspace file fingerprint ignoring volatile build/vcs caches
/// (`.git`, `__pycache__`, `target`, `node_modules`, `.venv`).
pub fn validation_snapshot(workspace_root: &Path) -> String {
    let mut entries = Vec::new();
    let walker = WalkBuilder::new(workspace_root)
        .hidden(false)
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !matches!(
                name.as_ref(),
                ".git" | "__pycache__" | "target" | "node_modules" | ".venv" | ".mypy_cache" | ".pytest_cache"
            )
        })
        .build();
    for dent in walker.flatten() {
        if !dent.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        if let Ok(meta) = dent.metadata() {
            let rel = dent
                .path()
                .strip_prefix(workspace_root)
                .unwrap_or(dent.path())
                .display()
                .to_string();
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            entries.push(format!("{rel}:{}:{mtime}", meta.len()));
        }
    }
    entries.sort();
    sha256_hex(entries.join("\n").as_bytes())
}

pub struct BashTool;

impl ToolHandler for BashTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "bash".into(),
                description: "Execute a shell command in the workspace (supports timeout_secs, background=true, and output_artifacts for verified SHA-256 receipts).".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "command": { "type": "string" },
                        "description": { "type": "string", "description": "Short natural-language summary of what this command does (shown to the user)" },
                        "cwd": { "type": "string", "description": "Optional working directory" },
                        "timeout_secs": { "type": "integer", "description": "Timeout in seconds (default 120, max 1800)" },
                        "background": { "type": "boolean", "description": "Run asynchronously and return job_id" },
                        "require_escalated": { "type": "boolean", "description": "Request running outside the workspace OS sandbox (triggers user approval)" },
                        "expected_duration_secs": {
                            "type": "integer",
                            "description": "Predicted runtime in seconds when background=true (default 30, e.g. 60 for Rust build, 180 for Gradle/Android build). Event-driven completion notifications fire automatically; only call bash_control(action='wait') if no completion notice arrives past this estimate."
                        },
                        "output_artifacts": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional file paths expected to be created/updated by this command"
                        }
                    },
                    "required": ["command"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        if ctx
            .cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Relaxed))
        {
            return ToolExecutionResult::err_structured(
                "cancelled",
                "Shell command cancelled before execution",
                Some(json!({"cancelled": true, "local_stop": true})),
            );
        }
        let Some(command) = args.get("command").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing required 'command'", None);
        };
        let cwd = args
            .get("cwd")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| resolve_path(&ctx.workspace_root, p))
            .unwrap_or_else(|| ctx.workspace_root.clone());
        if ctx.permission_profile != nola_types::PermissionProfile::AllowAll
            && !path_within_workspace(&ctx.workspace_root, &cwd)
        {
            return ToolExecutionResult::err_structured(
                "workspace_escape",
                format!("shell cwd '{}' escapes workspace boundary", cwd.display()),
                None,
            );
        }
        if !cwd.exists() {
            return ToolExecutionResult::err_structured(
                "not_found",
                format!("shell cwd does not exist: {}", cwd.display()),
                None,
            );
        }
        if !cwd.is_dir() {
            return ToolExecutionResult::err_structured(
                "not_a_directory",
                format!("shell cwd is not a directory: {}", cwd.display()),
                None,
            );
        }
        let timeout_secs = args
            .get("timeout_secs")
            .and_then(|v| v.as_u64())
            .filter(|&n| n > 0)
            .unwrap_or(120)
            .clamp(1, 1800);
        let background = args
            .get("background")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let artifacts: Vec<std::path::PathBuf> = args
            .get("output_artifacts")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str())
                    .map(|p| resolve_path(&ctx.workspace_root, p))
                    .collect()
            })
            .unwrap_or_default();

        // Capture before-hashes for any declared output_artifacts within workspace
        let before_hashes: Vec<(std::path::PathBuf, Option<ContentVersion>)> = artifacts
            .iter()
            .filter(|p| path_within_workspace(&ctx.workspace_root, p))
            .map(|p| {
                let ver = read_workspace_regular_artifact(&ctx.workspace_root, p)
                    .map(|b| ContentVersion::Sha256(sha256_hex(&b)));
                (p.clone(), ver)
            })
            .collect();

        let mut cmd = match build_shell_command(
            command,
            &ctx.workspace_root,
            &cwd,
            ctx.sandbox_mode,
            ctx.permission_profile,
            ctx.network_allowed,
        ) {
            Ok(c) => c,
            Err(e) => return ToolExecutionResult::err_structured("sandbox_error", e, None),
        };

        if background {
            let expected_secs = args
                .get("expected_duration_secs")
                .and_then(|v| v.as_u64())
                .filter(|&n| n > 0)
                .unwrap_or(30)
                .clamp(5, 1800);
            return match ctx.shell.spawn_background(cmd, command, &ctx.session_id, expected_secs) {
                Ok(job_id) => ToolExecutionResult::ok_structured(
                    json!({
                        "job_id": job_id,
                        "background": true,
                        "command": command,
                        "expected_duration_secs": expected_secs,
                        "recommended_check_after_ms": expected_secs.saturating_mul(1_000),
                        "event_driven_completion": true,
                        "hint": "Event-driven completion notification is active. Do NOT poll rapidly; if no completion notice arrives past expected_duration_secs, call bash_control(action='wait') without wait_ms for an idempotent event-driven wait."
                    }),
                    format!("Started background shell {job_id} (expected ~{expected_secs}s; event-driven completion active)"),
                ),
                Err(e) => ToolExecutionResult::err_structured("spawn_error", e, None),
            };
        }

        configure_process_group(&mut cmd);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return ToolExecutionResult::err_structured(
                    "spawn_error",
                    format!("failed to spawn shell: {e}"),
                    None,
                )
            }
        };

        let started = Instant::now();
        let out_buf = Arc::new(Mutex::new(HeadTailCapture::default()));
        let err_buf = Arc::new(Mutex::new(HeadTailCapture::default()));
        let t_out = child.stdout.take().map(|mut s| {
            let b = Arc::clone(&out_buf);
            thread::spawn(move || drain_head_tail(&mut s, &b))
        });
        let t_err = child.stderr.take().map(|mut s| {
            let b = Arc::clone(&err_buf);
            thread::spawn(move || drain_head_tail(&mut s, &b))
        });

        let deadline = started + Duration::from_secs(timeout_secs);
        let mut timed_out = false;
        let mut cancelled = false;
        let mut reaped = false;
        let mut exit_code: Option<i32> = None;
        loop {
            #[cfg(unix)]
            {
                if child_exited_without_reap(&child) {
                    break;
                }
            }
            #[cfg(not(unix))]
            {
                match child.try_wait() {
                    Ok(Some(st)) => {
                        reaped = true;
                        exit_code = Some(st.code().unwrap_or(-1));
                        break;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        exit_code = Some(-1);
                        break;
                    }
                }
            }
            if ctx
                .cancel
                .as_ref()
                .is_some_and(|c| c.load(Ordering::Relaxed))
            {
                cancelled = true;
                kill_shell_group(&mut child);
                reaped = true;
                exit_code = Some(130);
                break;
            }
            if Instant::now() >= deadline {
                timed_out = true;
                kill_shell_group(&mut child);
                reaped = true;
                exit_code = Some(124);
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        let grace_deadline = (Instant::now() + Duration::from_millis(250)).min(deadline);
        if finish_pipe_readers(
            &mut child,
            reaped,
            t_out,
            t_err,
            grace_deadline,
            SHELL_KILL_GRACE,
            Duration::from_millis(200),
            ctx.cancel.as_ref(),
        ) {
            cancelled = true;
            exit_code = Some(130);
        }
        let reaped_status = if !reaped {
            match child.try_wait() {
                Ok(Some(st)) => Some(st),
                Ok(None) => child.wait().ok(),
                Err(_) => None,
            }
        } else {
            None
        };
        let exit_code = exit_code.unwrap_or_else(|| {
            reaped_status.and_then(|st| st.code()).unwrap_or(-1)
        });
        let duration_ms = started.elapsed().as_millis() as u64;

        let (stdout, stdout_omitted, stdout_full) =
            std::mem::take(&mut *out_buf.lock().unwrap()).into_preview_and_full();
        let (stderr, stderr_omitted, stderr_full) =
            std::mem::take(&mut *err_buf.lock().unwrap()).into_preview_and_full();

        // Preserve full stdout/stderr in session-scoped OutputStore when output exceeded 256 KiB!
        let mut full_output_id: Option<String> = None;
        let mut full_output_available: Option<bool> = None;
        let mut full_output_error: Option<String> = None;
        if stdout_full.is_some() || stderr_full.is_some() || stdout_omitted > 0 || stderr_omitted > 0
        {
            let full_out = stdout_full.as_deref().unwrap_or(&stdout);
            let full_err = stderr_full.as_deref().unwrap_or(&stderr);
            let mut sections = Vec::new();
            if !full_out.is_empty() {
                sections.push(format!("=== stdout ===\n{full_out}"));
            }
            if !full_err.is_empty() {
                sections.push(format!("=== stderr ===\n{full_err}"));
            }
            let combined = sections.join("\n\n");
            match ctx
                .output_store
                .save_scoped(&ctx.session_id, "bash", &combined)
            {
                Ok(meta) => {
                    full_output_id = Some(meta.output_id);
                    full_output_available = Some(true);
                }
                Err(e) => {
                    full_output_available = Some(false);
                    full_output_error = Some(e);
                }
            }
        }

        // Compute authoritative VersionTransitions for declared output_artifacts
        let mut effects = Vec::new();
        for (path, before) in before_hashes {
            let after = read_workspace_regular_artifact(&ctx.workspace_root, &path).map(|b| {
                let sha = sha256_hex(&b);
                ctx.file_state.record(&path, sha.clone());
                ContentVersion::Sha256(sha)
            });
            let (op, transition) = match (before, after) {
                (None, Some(a)) => (ResourceOperation::Create, VersionTransition::Created { after: a }),
                (Some(b), Some(a)) if b != a => (
                    ResourceOperation::Edit,
                    VersionTransition::Modified { before: b, after: a },
                ),
                (Some(b), Some(a)) => (
                    ResourceOperation::Edit,
                    VersionTransition::Unchanged { version: a.max_or(b) },
                ),
                (Some(b), None) => (
                    ResourceOperation::Delete,
                    VersionTransition::Deleted { before: b },
                ),
                (None, None) => (
                    ResourceOperation::Create,
                    VersionTransition::Unobservable {
                        reason: "artifact was not created".into(),
                    },
                ),
            };
            effects.push(ResourceEffect {
                uri: path.display().to_string(),
                operation: op,
                transition,
            });
        }

        let mut data = json!({
            "exit_code": exit_code,
            "timed_out": timed_out,
            "cancelled": cancelled,
            "duration_ms": duration_ms,
            "stdout": stdout,
            "stderr": stderr,
            "effects": effects
        });
        if timed_out || cancelled {
            data["local_stop"] = json!(true);
        }
        if stdout_omitted > 0 || stderr_omitted > 0 {
            data["omitted_bytes"] = json!({"stdout": stdout_omitted, "stderr": stderr_omitted});
        }
        if let Some(id) = full_output_id {
            data["full_output_id"] = json!(id);
        }
        if let Some(avail) = full_output_available {
            data["full_output_available"] = json!(avail);
        }
        if let Some(err) = full_output_error {
            data["spill_error"] = json!(err);
        }
        let first_err_line = stderr
            .lines()
            .chain(stdout.lines())
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(|l| {
                let clipped: String = l.chars().take(160).collect();
                clipped
            });
        if exit_code != 0
            && (stderr.contains("Operation not permitted")
                || stderr.contains("Permission denied"))
        {
            data["sandbox_hint"] = json!(format!(
                "Write was rejected by the OS sandbox. Writes are restricted to workspace_root '{}'. Retrying with `cd` or `git -C` to a parent/external path will fail the same way; ask the user to run from the repository root or switch permission mode.",
                ctx.workspace_root.display()
            ));
        }
        let summary = if cancelled {
            format!("Shell command cancelled ({duration_ms}ms)")
        } else if timed_out {
            format!("Shell command timed out after {timeout_secs}s")
        } else if exit_code != 0 {
            if let Some(err_line) = first_err_line {
                format!("Shell exited with status {exit_code} ({duration_ms}ms): {err_line}")
            } else {
                format!("Shell exited with status {exit_code} ({duration_ms}ms)")
            }
        } else {
            format!("Shell exited with status 0 ({duration_ms}ms)")
        };
        let mut res = if cancelled {
            ToolExecutionResult::err_structured("cancelled", summary, Some(data))
        } else if timed_out {
            ToolExecutionResult::err_structured("timeout", summary, Some(data))
        } else {
            let mut r = ToolExecutionResult::ok_structured(data, summary);
            if exit_code != 0 {
                r.is_error = true;
            }
            r
        };
        res.effects = effects;
        res
    }
}

trait ContentVersionExt {
    fn max_or(self, _other: Self) -> Self;
}
impl ContentVersionExt for ContentVersion {
    fn max_or(self, _other: Self) -> Self {
        self
    }
}

pub struct BashControlTool;

impl ToolHandler for BashControlTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            schema: ToolSchema {
                name: "bash_control".into(),
                description: "Listen for completion, inspect CPU/output health, or stop background bash jobs. Supports action='wait_any' to multiplex multiple concurrent jobs on one event-driven Condvar (wakes immediately on completion or interactive prompt). Omit wait_ms to use idempotent expected-duration wait windows.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "job_id": { "type": "string", "description": "Required for status/wait/stop" },
                        "job_ids": {
                            "type": "array",
                            "items": { "type": "string" },
                            "description": "Optional list of job IDs for action='wait_any' (omit to listen on all running jobs in this conversation)"
                        },
                        "action": { "type": "string", "enum": ["status", "wait", "wait_any", "stop"] },
                        "wait_ms": { "type": "integer", "description": "Optional max listen duration in ms (50..300000). Omit to use the automatic idempotent wait window derived from expected_duration_secs." }
                    },
                    "required": ["action"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("status");
        if action == "wait_any" {
            let job_ids: Vec<String> = args
                .get("job_ids")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let wait_ms = args
                .get("wait_ms")
                .and_then(|v| v.as_u64())
                .filter(|&n| n > 0)
                .map(|n| n.clamp(50, 300_000));
            return match ctx.shell.wait_any_jobs(&job_ids, &ctx.session_id, wait_ms, ctx.cancel.as_ref()) {
                Ok(data) => {
                    let triggered = data["triggered_job_ids"]
                        .as_array()
                        .map(|a| a.len())
                        .unwrap_or(0);
                    let total = data["jobs"].as_array().map(|a| a.len()).unwrap_or(0);
                    ToolExecutionResult::ok_structured(
                        data,
                        format!("wait_any: {triggered}/{total} job(s) triggered"),
                    )
                }
                Err(e) => ToolExecutionResult::err_structured("job_error", e, None),
            };
        }
        let Some(job_id) = args.get("job_id").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'job_id'", None);
        };
        if !matches!(action, "status" | "wait" | "stop") {
            return ToolExecutionResult::err_structured(
                "invalid_action",
                format!(
                    "unsupported bash_control action '{action}'; expected 'status', 'wait', 'wait_any', or 'stop'"
                ),
                None,
            );
        }
        let wait_ms = match action {
            "wait" => args
                .get("wait_ms")
                .and_then(|v| v.as_u64())
                .filter(|&n| n > 0)
                .map(|n| n.clamp(50, 300_000)),
            _ => Some(0),
        };
        let stop = action == "stop";
        match ctx.shell.poll_job(job_id, &ctx.session_id, wait_ms, stop, ctx.cancel.as_ref()) {
            Ok(data) => {
                let running = data["running"].as_bool().unwrap_or(false);
                let health = data["health"].as_str().unwrap_or("unknown").to_string();
                ToolExecutionResult::ok_structured(
                    data,
                    format!("Job {job_id} ({action}, running={running}, health={health})"),
                )
            }
            Err(e) => ToolExecutionResult::err_structured("job_error", e, None),
        }
    }
}
