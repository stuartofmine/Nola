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
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use ignore::WalkBuilder;
use nola_types::{
    sha256_hex, CapabilityDomain, ContentVersion, ResourceEffect, ResourceOperation,
    ToolExecutionResult, ToolSchema, ToolSpec, ToolTier, VersionTransition,
};
use serde_json::{json, Value};

use crate::file_pipeline::{path_within_workspace, resolve_path};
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

#[cfg(unix)]
fn child_exited_without_reap(pid: libc::pid_t) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let rc = unsafe {
        libc::waitid(
            libc::P_PID,
            pid as libc::id_t,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    #[cfg(target_os = "linux")]
    let exited_pid = unsafe { info.si_pid() };
    #[cfg(not(target_os = "linux"))]
    let exited_pid = info.si_pid;
    rc == 0 && exited_pid == pid
}

fn kill_process_group(child: &mut Child) {
    #[cfg(unix)]
    {
        let pgid = child.id() as libc::pid_t;
        if pgid > 0 {
            unsafe {
                libc::kill(-pgid, libc::SIGTERM);
            }
            let grace_deadline = Instant::now() + Duration::from_millis(150);
            while Instant::now() < grace_deadline {
                if child_exited_without_reap(pgid) {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            // Send SIGKILL to the process group BEFORE reaping `child` so the PGID
            // cannot be recycled while any SIGTERM-ignoring grandchild is still alive.
            unsafe {
                libc::kill(-pgid, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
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

fn configure_process_group(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
}

struct BackgroundJob {
    seq: u64,
    owner: String,
    command: String,
    child: Mutex<Child>,
    readers: Vec<thread::JoinHandle<()>>,
    stdout: Arc<Mutex<Vec<u8>>>,
    stderr: Arc<Mutex<Vec<u8>>>,
    stdout_cursor: Mutex<usize>,
    stderr_cursor: Mutex<usize>,
    exit_code: Mutex<Option<i32>>,
}

impl BackgroundJob {
    fn observed_exit_code(&self) -> Option<i32> {
        // If explicitly stopped (exit_code already recorded), report non-running immediately
        // without waiting for pipe reader threads to finish draining.
        if let Some(code) = *self.exit_code.lock().unwrap() {
            return Some(code);
        }
        // A process may have exited while its last bytes are still in an OS pipe.
        if !self.readers.iter().all(thread::JoinHandle::is_finished) {
            return None;
        }
        let mut child = self.child.lock().unwrap();
        let mut exit = self.exit_code.lock().unwrap();
        if exit.is_none() {
            *exit = child.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1));
        }
        *exit
    }
}

/// Manages foreground and background shell processes cleanly (kills process groups on Drop).
#[derive(Default)]
pub struct ShellExecutionPipeline {
    jobs: Mutex<BTreeMap<String, Arc<BackgroundJob>>>,
    next_id: Mutex<u64>,
}

impl Drop for ShellExecutionPipeline {
    fn drop(&mut self) {
        if let Ok(jobs) = self.jobs.lock() {
            for job in jobs.values() {
                let mut ch = job.child.lock().unwrap();
                kill_process_group(&mut ch);
            }
        }
    }
}

impl ShellExecutionPipeline {
    pub fn close_for_conversation(&self, owner: &str) {
        let jobs: Vec<_> = self.jobs.lock().unwrap().extract_if(.., |_, job| job.owner == owner)
            .map(|(_, job)| job).collect();
        for job in jobs {
            let mut child = job.child.lock().unwrap();
            kill_process_group(&mut child);
            let mut exit = job.exit_code.lock().unwrap();
            if exit.is_none() {
                *exit = Some(-1);
            }
        }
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
        let mut exited: Vec<(u64, String)> = jobs
            .iter()
            .filter(|(_, job)| job.observed_exit_code().is_some())
            .map(|(id, job)| (job.seq, id.clone()))
            .collect();
        if exited.len() <= max_retained {
            return;
        }
        exited.sort_unstable_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let to_evict = exited.len() - max_retained;
        for (_, id) in exited.into_iter().take(to_evict) {
            jobs.remove(&id);
        }
    }

    fn spawn_background(&self, mut cmd: std::process::Command, raw_command: &str, owner: &str) -> Result<String, String> {
        configure_process_group(&mut cmd);
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn background command: {e}"))?;
        let out_buf = Arc::new(Mutex::new(Vec::new()));
        let err_buf = Arc::new(Mutex::new(Vec::new()));

        let mut readers = Vec::new();
        if let Some(mut stdout) = child.stdout.take() {
            let buf = Arc::clone(&out_buf);
            readers.push(thread::spawn(move || drain_pipe(&mut stdout, &buf)));
        }
        if let Some(mut stderr) = child.stderr.take() {
            let buf = Arc::clone(&err_buf);
            readers.push(thread::spawn(move || drain_pipe(&mut stderr, &buf)));
        }

        let (seq, id) = {
            let mut n = self.next_id.lock().unwrap();
            *n += 1;
            (*n, format!("job_{}", *n))
        };
        let job = Arc::new(BackgroundJob {
            seq,
            command: raw_command.to_string(),
            owner: owner.to_owned(),
            child: Mutex::new(child),
            readers,
            stdout: out_buf,
            stderr: err_buf,
            stdout_cursor: Mutex::new(0),
            stderr_cursor: Mutex::new(0),
            exit_code: Mutex::new(None),
        });
        let mut guard = self.jobs.lock().unwrap();
        guard.insert(id.clone(), job);
        Self::prune_exited_locked(&mut guard);
        Ok(id)
    }

    fn poll_job(
        &self,
        job_id: &str,
        owner: &str,
        wait_ms: u64,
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

        let mut cancelled = false;
        if stop {
            let mut ch = job.child.lock().unwrap();
            kill_process_group(&mut ch);
            *job.exit_code.lock().unwrap() = Some(-1);
        } else {
            let deadline = Instant::now() + Duration::from_millis(wait_ms);
            loop {
                if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                    cancelled = true;
                    break;
                }
                if job.observed_exit_code().is_some() {
                    break;
                }
                if Instant::now() >= deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(25));
            }
        }

        let exit_code = job.observed_exit_code();
        let (stdout_chunk, out_cursor) = read_incremental(&job.stdout, &job.stdout_cursor);
        let (stderr_chunk, err_cursor) = read_incremental(&job.stderr, &job.stderr_cursor);

        let mut res = json!({
            "job_id": job_id,
            "running": exit_code.is_none(),
            "exit_code": exit_code,
            "stdout": stdout_chunk,
            "stderr": stderr_chunk,
            "stdout_cursor": out_cursor,
            "stderr_cursor": err_cursor,
        });
        if stop || cancelled {
            res["local_stop"] = json!(true);
        }
        if cancelled {
            res["cancelled"] = json!(true);
        }
        Ok(res)
    }
}

fn drain_pipe(reader: &mut dyn Read, target: &Mutex<Vec<u8>>) {
    let mut chunk = [0u8; 4096];
    while let Ok(n) = reader.read(&mut chunk) {
        if n == 0 {
            break;
        }
        if let Ok(mut buf) = target.lock() {
            let remaining = MAX_CAPTURED_BYTES.saturating_sub(buf.len());
            if remaining > 0 {
                buf.extend_from_slice(&chunk[..n.min(remaining)]);
            }
        }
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
                        "cwd": { "type": "string", "description": "Optional working directory" },
                        "timeout_secs": { "type": "integer", "description": "Timeout in seconds (default 120, max 1800)" },
                        "background": { "type": "boolean", "description": "Run asynchronously and return job_id" },
                        "require_escalated": { "type": "boolean", "description": "Request running outside the workspace OS sandbox (triggers user approval)" },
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
            return match ctx.shell.spawn_background(cmd, command, &ctx.session_id) {
                Ok(job_id) => ToolExecutionResult::ok_structured(
                    json!({"job_id": job_id, "background": true, "command": command}),
                    format!("Started background shell {job_id}"),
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
        let mut exit_code = loop {
            match child.try_wait() {
                Ok(Some(st)) => {
                    reaped = true;
                    break st.code().unwrap_or(-1);
                }
                Ok(None) => {
                    if ctx
                        .cancel
                        .as_ref()
                        .is_some_and(|c| c.load(Ordering::Relaxed))
                    {
                        cancelled = true;
                        kill_process_group(&mut child);
                        reaped = true;
                        break 130;
                    }
                    if Instant::now() >= deadline {
                        timed_out = true;
                        kill_process_group(&mut child);
                        reaped = true;
                        break 124;
                    }
                    thread::sleep(Duration::from_millis(20));
                }
                Err(_) => break -1,
            }
        };
        let pipes_finished = |out: &Option<thread::JoinHandle<()>>,
                              err: &Option<thread::JoinHandle<()>>| {
            out.as_ref().is_none_or(thread::JoinHandle::is_finished)
                && err.as_ref().is_none_or(thread::JoinHandle::is_finished)
        };
        if !pipes_finished(&t_out, &t_err) {
            let grace_deadline = (Instant::now() + Duration::from_millis(250)).min(deadline);
            while !pipes_finished(&t_out, &t_err) {
                if ctx
                    .cancel
                    .as_ref()
                    .is_some_and(|c| c.load(Ordering::Relaxed))
                {
                    cancelled = true;
                    exit_code = 130;
                    break;
                }
                if Instant::now() >= grace_deadline {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
            if !pipes_finished(&t_out, &t_err) {
                if !reaped {
                    kill_process_group(&mut child);
                    reaped = true;
                }
                let kill_deadline = Instant::now() + Duration::from_millis(200);
                while !pipes_finished(&t_out, &t_err) && Instant::now() < kill_deadline {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
        let _ = reaped;
        if let Some(h) = t_out {
            if h.is_finished() {
                let _ = h.join();
            }
        }
        if let Some(h) = t_err {
            if h.is_finished() {
                let _ = h.join();
            }
        }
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
                description: "Inspect, wait on, or stop a background bash job and retrieve incremental stdout/stderr.".into(),
                parameters: json!({
                    "type": "object",
                    "properties": {
                        "job_id": { "type": "string" },
                        "action": { "type": "string", "enum": ["status", "wait", "stop"] },
                        "wait_ms": { "type": "integer", "description": "Wait duration in ms for action=wait (default 2000)" }
                    },
                    "required": ["job_id", "action"]
                }),
            },
            tier: ToolTier::Core,
            domain: CapabilityDomain::Process,
            read_only: false,
        }
    }

    fn execute(&self, ctx: &ToolContext, args: Value) -> ToolExecutionResult {
        let Some(job_id) = args.get("job_id").and_then(|v| v.as_str()) else {
            return ToolExecutionResult::err_structured("missing_param", "missing 'job_id'", None);
        };
        let action = args
            .get("action")
            .and_then(|v| v.as_str())
            .unwrap_or("status");
        if !matches!(action, "status" | "wait" | "stop") {
            return ToolExecutionResult::err_structured(
                "invalid_action",
                format!(
                    "unsupported bash_control action '{action}'; expected 'status', 'wait', or 'stop'"
                ),
                None,
            );
        }
        let wait_ms = match action {
            "wait" => args
                .get("wait_ms")
                .and_then(|v| v.as_u64())
                .filter(|&n| n > 0)
                .unwrap_or(2_000)
                .clamp(50, 60_000),
            _ => 0,
        };
        let stop = action == "stop";
        match ctx.shell.poll_job(job_id, &ctx.session_id, wait_ms, stop, ctx.cancel.as_ref()) {
            Ok(data) => {
                let running = data["running"].as_bool().unwrap_or(false);
                ToolExecutionResult::ok_structured(
                    data,
                    format!("Job {job_id} ({action}, running={running})"),
                )
            }
            Err(e) => ToolExecutionResult::err_structured("job_error", e, None),
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn bash_control_stop_reports_not_running_immediately() {
        let pipeline = ShellExecutionPipeline::default();
        let mut cmd = std::process::Command::new("/bin/bash");
        cmd.args(["-lc", "sleep 30"]);
        let job_id = pipeline.spawn_background(cmd, "sleep 30", "owner").unwrap();
        assert!(pipeline.list_jobs_for(Some("other")).is_empty());
        assert_eq!(pipeline.list_jobs_for(Some("owner")).len(), 1);
        assert!(pipeline.poll_job(&job_id, "other", 0, true, None).is_err());
        let stopped = pipeline.poll_job(&job_id, "owner", 0, true, None).unwrap();
        assert_eq!(stopped["running"], json!(false));
        assert_eq!(stopped["exit_code"], json!(-1));
        assert_eq!(stopped["local_stop"], json!(true));
    }

    #[test]
    fn p2_37_shell_pipeline_prunes_oldest_exited_jobs_and_retains_running_jobs() {
        let pipeline = ShellExecutionPipeline::default();

        // Spawn one long-running job that must never be evicted
        let mut sleep_cmd = std::process::Command::new("/bin/bash");
        sleep_cmd.args(["-lc", "sleep 30"]);
        let running_id = pipeline
            .spawn_background(sleep_cmd, "sleep 30", "owner")
            .unwrap();

        // Spawn more finished jobs than MAX_RETAINED_EXITED_JOBS
        let mut finished_ids = Vec::new();
        for i in 0..(MAX_RETAINED_EXITED_JOBS + 3) {
            let cmd = std::process::Command::new("true");
            let id = pipeline
                .spawn_background(cmd, &format!("true_{i}"), "owner")
                .unwrap();
            let polled = pipeline.poll_job(&id, "owner", 2_000, false, None).unwrap();
            assert_eq!(polled["running"], json!(false));
            finished_ids.push(id);
        }

        // Trigger one more spawn so all prior finished jobs are observed as exited and pruned
        let final_cmd = std::process::Command::new("true");
        let final_id = pipeline
            .spawn_background(final_cmd, "true_final", "owner")
            .unwrap();
        let _ = pipeline
            .poll_job(&final_id, "owner", 2_000, false, None)
            .unwrap();

        let jobs = pipeline.jobs.lock().unwrap();
        assert!(
            jobs.contains_key(&running_id),
            "running job must never be evicted"
        );
        // Oldest finished jobs must have been evicted
        assert!(
            !jobs.contains_key(&finished_ids[0]),
            "oldest finished job should be evicted"
        );
        assert!(
            !jobs.contains_key(&finished_ids[1]),
            "second oldest finished job should be evicted"
        );
        // Most recent finished jobs must be retained
        assert!(
            jobs.contains_key(finished_ids.last().unwrap()),
            "newest finished job should be retained"
        );
        let exited_count = jobs
            .values()
            .filter(|j| j.observed_exit_code().is_some())
            .count();
        assert!(
            exited_count <= MAX_RETAINED_EXITED_JOBS + 1,
            "exited jobs should remain bounded near MAX_RETAINED_EXITED_JOBS (got {exited_count})"
        );
        drop(jobs);

        // Clean up the running sleep job
        let _ = pipeline.poll_job(&running_id, "owner", 0, true, None);
    }
}
