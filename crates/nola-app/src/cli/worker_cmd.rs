// SPDX-License-Identifier: Apache-2.0
//! `nola worker` CLI subcommand — RFC-001 Heterogeneous Verification Worker:
//! Pulls jobs from `nola server` over authenticated HTTPS, isolates each slot under
//! `<work-dir>/slots/slot-<id>/repo`, scrubs subprocess secrets via `clean_subprocess_env`,
//! renews leases & handles remote cancellation, and uploads artifacts & results.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use nola_engine::clean_subprocess_env;
use reqwest::blocking::Client;
use serde_json::{json, Value};

const MAX_CAPTURED_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const HEARTBEAT_INTERVAL_MS: u64 = 10_000;
const JOB_RENEW_INTERVAL_MS: u64 = 3_000;

#[derive(Debug, Clone)]
struct WorkerCliConfig {
    host: String,
    token: String,
    os: String,
    caps: Vec<String>,
    slots: usize,
    work_dir: PathBuf,
    once: bool,
    poll_ms: u64,
}

fn default_os_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

fn parse_worker_args(args: &[String]) -> Result<WorkerCliConfig, String> {
    let mut host = std::env::var("NOLA_WORKER_HOST").unwrap_or_default();
    let mut token = std::env::var("NOLA_WORKER_TOKEN").unwrap_or_default();
    let mut os = default_os_name().to_string();
    let mut caps: Vec<String> = Vec::new();
    let mut slots: usize = 1;
    let mut work_dir = std::env::temp_dir().join("nola-worker");
    let mut once = false;
    let mut poll_ms: u64 = 1500;

    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let next_val = |idx: &mut usize| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("missing value for {arg}"))
        };
        match arg {
            "--host" => host = next_val(&mut i)?,
            "--token" => token = next_val(&mut i)?,
            "--os" => os = next_val(&mut i)?.to_ascii_lowercase(),
            "--cap" => caps.push(next_val(&mut i)?.to_ascii_lowercase()),
            "--slots" => {
                slots = next_val(&mut i)?
                    .parse::<usize>()
                    .map_err(|_| "invalid --slots".to_string())?
                    .max(1);
            }
            "--work-dir" => work_dir = PathBuf::from(next_val(&mut i)?),
            "--once" => once = true,
            "--poll-ms" => {
                poll_ms = next_val(&mut i)?
                    .parse::<u64>()
                    .map_err(|_| "invalid --poll-ms".to_string())?
                    .max(100);
            }
            other if other.starts_with("--host=") => host = other["--host=".len()..].to_string(),
            other if other.starts_with("--token=") => token = other["--token=".len()..].to_string(),
            other if other.starts_with("--os=") => os = other["--os=".len()..].to_ascii_lowercase(),
            other if other.starts_with("--cap=") => {
                caps.push(other["--cap=".len()..].to_ascii_lowercase())
            }
            other if other.starts_with("--work-dir=") => {
                work_dir = PathBuf::from(&other["--work-dir=".len()..])
            }
            other => return Err(format!("unknown worker flag '{other}'")),
        }
        i += 1;
    }

    let host = host.trim().trim_end_matches('/').to_string();
    if host.is_empty() {
        return Err("missing --host <url> (or NOLA_WORKER_HOST)".into());
    }
    if token.trim().is_empty() {
        return Err("missing --token <nola_wrk_...> (or NOLA_WORKER_TOKEN)".into());
    }
    if caps.is_empty() {
        caps.push("default".to_string());
    }
    Ok(WorkerCliConfig {
        host,
        token: token.trim().to_string(),
        os,
        caps,
        slots,
        work_dir,
        once,
        poll_ms,
    })
}

struct BusySlotGuard(Arc<AtomicUsize>);
impl BusySlotGuard {
    fn acquire(counter: &Arc<AtomicUsize>) -> Self {
        counter.fetch_add(1, Ordering::AcqRel);
        Self(Arc::clone(counter))
    }
}
impl Drop for BusySlotGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(crate) fn handle_worker_cmd(args: &[String]) -> Result<u8, String> {
    let cfg = parse_worker_args(args)?;
    fs::create_dir_all(&cfg.work_dir).map_err(|e| format!("failed to create work-dir: {e}"))?;
    let client = Client::builder()
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| format!("failed to build http client: {e}"))?;

    let active_slots = Arc::new(AtomicUsize::new(0));
    let stop_flag = Arc::new(AtomicBool::new(false));
    send_heartbeat(&client, &cfg, 0)?;

    // Keep node heartbeat alive during long builds so the node never appears
    // falsely offline after DEFAULT_NODE_TTL_MS (45s) and always reports live busy_slots.
    let hb_stop = Arc::clone(&stop_flag);
    let hb_active = Arc::clone(&active_slots);
    let hb_client = client.clone();
    let hb_cfg = cfg.clone();
    let hb_handle = std::thread::spawn(move || {
        let mut last = Instant::now();
        while !hb_stop.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(250));
            if hb_stop.load(Ordering::Acquire) {
                break;
            }
            if last.elapsed() >= Duration::from_millis(HEARTBEAT_INTERVAL_MS) {
                let busy = hb_active.load(Ordering::Acquire);
                let _ = send_heartbeat(&hb_client, &hb_cfg, busy);
                last = Instant::now();
            }
        }
    });

    let result = if cfg.once || cfg.slots <= 1 {
        run_slot_loop(&client, &cfg, 0, &active_slots, &stop_flag)
    } else {
        let mut handles = Vec::with_capacity(cfg.slots);
        for slot_id in 0..cfg.slots {
            let c = client.clone();
            let slot_cfg = cfg.clone();
            let active = Arc::clone(&active_slots);
            let stop = Arc::clone(&stop_flag);
            handles.push(std::thread::spawn(move || {
                run_slot_loop(&c, &slot_cfg, slot_id, &active, &stop)
            }));
        }
        let mut first_err: Option<String> = None;
        for h in handles {
            match h.join() {
                Ok(Ok(())) => {}
                Ok(Err(e)) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                }
                Err(_) => {
                    if first_err.is_none() {
                        first_err = Some("worker slot thread panicked".into());
                    }
                }
            }
        }
        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    };

    stop_flag.store(true, Ordering::Release);
    let _ = hb_handle.join();
    result.map(|()| 0)
}

fn run_slot_loop(
    client: &Client,
    cfg: &WorkerCliConfig,
    slot_id: usize,
    active_slots: &Arc<AtomicUsize>,
    stop_flag: &Arc<AtomicBool>,
) -> Result<(), String> {
    while !stop_flag.load(Ordering::Acquire) {
        if let Some(job) = pull_job(client, cfg, slot_id)? {
            execute_slot_job(client, cfg, slot_id, &job, active_slots)?;
            if cfg.once {
                return Ok(());
            }
        } else if cfg.once {
            return Ok(());
        } else {
            std::thread::sleep(Duration::from_millis(cfg.poll_ms));
        }
    }
    Ok(())
}

fn send_heartbeat(client: &Client, cfg: &WorkerCliConfig, busy_slots: usize) -> Result<Value, String> {
    let url = format!("{}/api/workers/heartbeat", cfg.host);
    let resp = client
        .post(&url)
        .bearer_auth(&cfg.token)
        .json(&json!({
            "capabilities": cfg.caps,
            "max_slots": cfg.slots,
            "busy_slots": busy_slots,
            "lockfile_hashes": [],
        }))
        .send()
        .map_err(|e| format!("heartbeat request failed: {e}"))?;
    let status = resp.status();
    let val: Value = resp.json().unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        return Err(format!("heartbeat rejected ({status}): {val}"));
    }
    Ok(val)
}

fn pull_job(client: &Client, cfg: &WorkerCliConfig, slot_id: usize) -> Result<Option<Value>, String> {
    let url = format!("{}/api/workers/jobs/pull", cfg.host);
    let resp = client
        .post(&url)
        .bearer_auth(&cfg.token)
        .json(&json!({
            "slot_id": slot_id,
            "lockfile_hashes": [],
        }))
        .send()
        .map_err(|e| format!("pull request failed: {e}"))?;
    let status = resp.status();
    let val: Value = resp.json().unwrap_or_else(|_| json!({}));
    if !status.is_success() {
        return Err(format!("pull rejected ({status}): {val}"));
    }
    Ok(val.get("job").filter(|j| !j.is_null()).cloned())
}

fn download_and_checkout_bundle(
    client: &Client,
    cfg: &WorkerCliConfig,
    run_id: &str,
    epoch: u64,
    slot_dir: &Path,
) -> Result<PathBuf, String> {
    let bundle_path = slot_dir.join("snapshot.bundle");
    let repo_dir = slot_dir.join("repo");
    fs::create_dir_all(slot_dir).map_err(|e| e.to_string())?;

    let url = format!("{}/api/workers/snaps/{run_id}/{epoch}.bundle", cfg.host);
    let resp = client
        .get(&url)
        .bearer_auth(&cfg.token)
        .send()
        .map_err(|e| format!("bundle fetch failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("bundle fetch returned {}", resp.status()));
    }
    let bytes = resp.bytes().map_err(|e| format!("bundle read failed: {e}"))?;
    fs::write(&bundle_path, &bytes).map_err(|e| format!("bundle write failed: {e}"))?;

    if !repo_dir.join(".git").exists() {
        fs::create_dir_all(&repo_dir).map_err(|e| e.to_string())?;
        run_git_local(&repo_dir, &["init"])?;
    }
    run_git_local(&repo_dir, &["config", "core.autocrlf", "false"])?;
    run_git_local(&repo_dir, &["config", "core.eol", "lf"])?;
    #[cfg(target_os = "windows")]
    {
        let _ = run_git_local(&repo_dir, &["config", "core.filemode", "false"]);
        let _ = run_git_local(&repo_dir, &["config", "core.longpaths", "true"]);
    }

    let bundle_str = bundle_path.to_string_lossy().to_string();
    let fetch_ref = resolve_bundle_head_ref(&repo_dir, &bundle_str).unwrap_or_else(|| "HEAD".to_string());
    run_git_local(&repo_dir, &["fetch", "--force", &bundle_str, &fetch_ref])?;
    run_git_local(&repo_dir, &["checkout", "--force", "FETCH_HEAD"])?;
    // Clean untracked source files while preserving hot build caches (target/, node_modules/).
    run_git_local(&repo_dir, &["clean", "-fd", "-e", "target/", "-e", "node_modules/"])?;
    Ok(repo_dir)
}

fn resolve_bundle_head_ref(dir: &Path, bundle_path: &str) -> Option<String> {
    let mut cmd = Command::new("git");
    nola_tools::process_util::hide_console_window(&mut cmd);
    let out = cmd.arg("-C").arg(dir).args(["bundle", "list-heads", bundle_path]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut first_ref: Option<String> = None;
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let _oid = parts.next();
        if let Some(r) = parts.next() {
            if r == "HEAD" {
                return Some("HEAD".to_string());
            }
            if first_ref.is_none() {
                first_ref = Some(r.to_string());
            }
        }
    }
    first_ref
}

fn spawn_bounded_pipe_reader<R: Read + Send + 'static>(
    mut reader: R,
    sink: Arc<Mutex<Vec<u8>>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    let mut buf = sink.lock().unwrap();
                    if buf.len() < MAX_CAPTURED_OUTPUT_BYTES {
                        let remain = MAX_CAPTURED_OUTPUT_BYTES - buf.len();
                        buf.extend_from_slice(&chunk[..n.min(remain)]);
                    }
                }
                Err(_) => break,
            }
        }
    })
}

fn run_git_local(dir: &Path, args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new("git");
    nola_tools::process_util::hide_console_window(&mut cmd);
    let out = cmd
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(|e| format!("git {:?} spawn failed: {e}", args))?;
    if !out.status.success() {
        return Err(format!(
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

fn execute_slot_job(
    client: &Client,
    cfg: &WorkerCliConfig,
    slot_id: usize,
    job: &Value,
    active_slots: &Arc<AtomicUsize>,
) -> Result<(), String> {
    let _busy_guard = BusySlotGuard::acquire(active_slots);
    let _ = send_heartbeat(client, cfg, active_slots.load(Ordering::Acquire));

    let job_id = job["job_id"].as_str().ok_or("missing job_id")?;
    let run_id = job["run_id"].as_str().ok_or("missing run_id")?;
    let epoch = job["epoch"].as_u64().unwrap_or(1);
    let mode = job["mode"].as_str().unwrap_or("verifier");
    let command_str = job["command"].as_str().unwrap_or("true");

    let slot_dir = cfg.work_dir.join("slots").join(format!("slot-{slot_id}"));
    let sandbox_home = slot_dir.join("home");
    fs::create_dir_all(&sandbox_home).map_err(|e| e.to_string())?;

    let repo_dir = match download_and_checkout_bundle(client, cfg, run_id, epoch, &slot_dir) {
        Ok(dir) => dir,
        Err(err) => {
            complete_job(client, cfg, job_id, "failed", Some(-1), &err)?;
            return Ok(());
        }
    };

    let clean_env = clean_subprocess_env(&sandbox_home);
    let mut cmd = if cfg!(target_os = "windows") {
        let mut c = Command::new("cmd");
        c.args(["/C", command_str]);
        c
    } else {
        let mut c = Command::new("/bin/sh");
        c.args(["-c", command_str]);
        c
    };
    nola_tools::process_util::hide_console_window(&mut cmd);
    cmd.current_dir(&repo_dir)
        .env_clear()
        .envs(&clean_env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            complete_job(client, cfg, job_id, "failed", Some(-1), &format!("spawn failed: {e}"))?;
            return Ok(());
        }
    };

    // Drain stdout and stderr concurrently so verbose builds (>64 KiB) never deadlock on full OS pipes.
    let output_buf = Arc::new(Mutex::new(Vec::<u8>::new()));
    let stdout_handle = child.stdout.take().map(|r| spawn_bounded_pipe_reader(r, Arc::clone(&output_buf)));
    let stderr_handle = child.stderr.take().map(|r| spawn_bounded_pipe_reader(r, Arc::clone(&output_buf)));

    let done = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let renew_done = Arc::clone(&done);
    let renew_cancelled = Arc::clone(&cancelled);
    let renew_client = client.clone();
    let renew_cfg = cfg.clone();
    let renew_job_id = job_id.to_string();

    let renew_handle = std::thread::spawn(move || {
        let mut last_renew = Instant::now();
        while !renew_done.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(250));
            if renew_done.load(Ordering::Acquire) {
                break;
            }
            if last_renew.elapsed() < Duration::from_millis(JOB_RENEW_INTERVAL_MS) {
                continue;
            }
            last_renew = Instant::now();
            let url = format!("{}/api/workers/jobs/{renew_job_id}/renew", renew_cfg.host);
            if let Ok(resp) = renew_client
                .post(&url)
                .bearer_auth(&renew_cfg.token)
                .json(&json!({ "progress": "running" }))
                .send()
            {
                if let Ok(v) = resp.json::<Value>() {
                    if v["cancel"].as_bool() == Some(true) {
                        renew_cancelled.store(true, Ordering::Release);
                        break;
                    }
                }
            }
        }
    });

    let mut exit_code: Option<i32> = None;
    loop {
        if cancelled.load(Ordering::Acquire) {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code();
                break;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break,
        }
    }
    done.store(true, Ordering::Release);
    let _ = renew_handle.join();
    if let Some(h) = stdout_handle {
        let _ = h.join();
    }
    if let Some(h) = stderr_handle {
        let _ = h.join();
    }

    let out = {
        let bytes = output_buf.lock().unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let log_name = format!("{}-{}.log", cfg.os, slot_id);
    let _ = upload_blob(client, cfg, job_id, &log_name, "text/plain", out.as_bytes());

    // In fixer mode, automatically capture and upload `git diff HEAD` as `fix.patch`
    // so the Host can run five-point `audit_git_patch` + `git apply`.
    if mode.eq_ignore_ascii_case("fixer") && !cancelled.load(Ordering::Acquire) && exit_code == Some(0) {
        let mut diff_cmd = Command::new("git");
        nola_tools::process_util::hide_console_window(&mut diff_cmd);
        if let Ok(diff_out) = diff_cmd.arg("-C").arg(&repo_dir).args(["diff", "HEAD"]).output() {
            if diff_out.status.success() && !diff_out.stdout.is_empty() {
                let _ = upload_blob(client, cfg, job_id, "fix.patch", "text/x-diff", &diff_out.stdout);
            }
        }
    }

    let (status, summary) = if cancelled.load(Ordering::Acquire) {
        ("cancelled", "cancelled by host".to_string())
    } else if exit_code == Some(0) {
        ("completed", out.trim().chars().take(1024).collect())
    } else {
        ("failed", out.trim().chars().take(1024).collect())
    };
    complete_job(client, cfg, job_id, status, exit_code, &summary)?;
    Ok(())
}

fn upload_blob(
    client: &Client,
    cfg: &WorkerCliConfig,
    job_id: &str,
    name: &str,
    content_type: &str,
    bytes: &[u8],
) -> Result<(), String> {
    let url = format!("{}/api/workers/jobs/{job_id}/blobs", cfg.host);
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let resp = client
        .post(&url)
        .bearer_auth(&cfg.token)
        .json(&json!({
            "name": name,
            "content_type": content_type,
            "data_base64": b64,
        }))
        .send()
        .map_err(|e| format!("blob upload failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("blob upload returned {}", resp.status()));
    }
    Ok(())
}

fn complete_job(
    client: &Client,
    cfg: &WorkerCliConfig,
    job_id: &str,
    status: &str,
    exit_code: Option<i32>,
    summary: &str,
) -> Result<(), String> {
    let url = format!("{}/api/workers/jobs/{job_id}/complete", cfg.host);
    let resp = client
        .post(&url)
        .bearer_auth(&cfg.token)
        .json(&json!({
            "status": status,
            "exit_code": exit_code,
            "summary": summary,
        }))
        .send()
        .map_err(|e| format!("complete failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("complete returned {}", resp.status()));
    }
    Ok(())
}
