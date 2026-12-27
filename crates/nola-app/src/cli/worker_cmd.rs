// SPDX-License-Identifier: Apache-2.0
//! `nola worker` CLI subcommand — RFC-001 Heterogeneous Verification Worker:
//! Pulls jobs from `nola server` over authenticated HTTPS, isolates each slot under
//! `<work-dir>/slots/slot-<id>/<attempt>/repo`, scrubs subprocess secrets via `clean_subprocess_env`,
//! renews leases & handles remote cancellation, and uploads artifacts & results.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use nola_engine::clean_subprocess_env;
use reqwest::blocking::Client;
use serde_json::{json, Value};

mod identity;
mod questions;
mod relay_worker;
mod runner;
mod screenshot;
mod service;
pub(crate) use service::desktop_worker_slots;
mod code;
#[cfg(windows)]
mod windows_sandbox;
pub(super) use runner::runner_main;

const MAX_CAPTURED_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const HEARTBEAT_INTERVAL_MS: u64 = 10_000;
const JOB_RENEW_INTERVAL_MS: u64 = 3_000;

#[derive(Clone)]
struct WorkerCliConfig {
    tasks: String,
    health: Option<PathBuf>,
    pin: Option<identity::Pin>,
    model_source: String,
    config_path: Option<PathBuf>,
    host: String,
    token: String,
    os: String,
    caps: Vec<String>,
    slots: usize,
    work_dir: PathBuf,
    once: bool,
    poll_ms: u64,
    relay_uri: Option<String>,
    tailcat_helper: Option<PathBuf>,
    tailcat_helper_sha256: Option<String>,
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

pub(super) fn delegated_requirement() -> &'static str {
    use crate::tui::i18n::TuiLocale;
    match TuiLocale::detect() {
        TuiLocale::En => "A trusted single-job runner uses the host API key. Direct TLS only. Use --trust from pairing. For relay, choose --model-source host or worker.",
        TuiLocale::ZhHans => "受信任的单任务执行进程使用主机的 API 密钥。仅支持 TLS 直连，需使用配对时生成的 --trust。中继连接请选择 --model-source host 或 worker。",
        TuiLocale::ZhHant => "受信任的單一任務執行程序使用主機的 API 金鑰。僅支援 TLS 直連，請使用配對時產生的 --trust。中繼連線請選擇 --model-source host 或 worker。",
        TuiLocale::Ja => "信頼された単一タスク用プロセスがホストの API キーを使用します。TLS 直接接続専用です。ペアリング時の --trust を使用してください。中継では --model-source host または worker を選択してください。",
        TuiLocale::Ko => "신뢰할 수 있는 단일 작업 프로세스에서 호스트 API 키를 사용합니다. TLS 직접 연결만 지원합니다. 페어링 시 생성된 --trust를 사용하세요. 릴레이는 --model-source host 또는 worker를 선택하세요.",
        TuiLocale::De => "Ein vertrauenswürdiger Prozess verwendet den API-Schlüssel des Hosts für eine Aufgabe. Nur direkte TLS-Verbindungen mit --trust aus der Kopplung. Für Relay --model-source host oder worker wählen.",
        TuiLocale::Es => "Un proceso de confianza usa la clave API del anfitrión para una sola tarea. Solo TLS directo con --trust del emparejamiento. Para retransmisión, elige --model-source host o worker.",
        TuiLocale::Fr => "Un processus de confiance utilise la clé API de l’hôte pour une seule tâche. TLS direct uniquement avec --trust fourni lors du jumelage. Pour le relais, choisissez --model-source host ou worker.",
        TuiLocale::Ru => "Доверенный процесс использует ключ API хоста для одной задачи. Только прямое соединение TLS с параметром --trust, полученным при сопряжении. Для ретранслятора выберите --model-source host или worker.",
    }
}

fn parse_worker_args(args: &[String]) -> Result<WorkerCliConfig, String> {
    let mut tasks = if cfg!(windows) { "models" } else { "all" }.to_string();
    let mut cert = None;
    let mut host = std::env::var("NOLA_WORKER_HOST").unwrap_or_default();
    let mut token = std::env::var("NOLA_WORKER_TOKEN").unwrap_or_default();
    let mut os = default_os_name().to_string();
    let mut caps: Vec<String> = Vec::new();
    let mut slots: usize = 1;
    let mut work_dir = std::env::temp_dir().join("nola-worker");
    let mut once = false;
    let mut model_source = "host".to_string();
    let mut config_path = None;
    let mut poll_ms: u64 = 1500;
    let mut relay_stdin = false;
    let mut tailcat_helper: Option<PathBuf> = None;
    let mut tailcat_helper_sha256: Option<String> = None;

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
            "--model-source" => model_source = next_val(&mut i)?,
            "--tasks" => tasks = next_val(&mut i)?,
            "--config" => config_path = Some(PathBuf::from(next_val(&mut i)?)),
            other if other.starts_with("--model-source=") => {
                model_source = other["--model-source=".len()..].into()
            }
            other if other.starts_with("--config=") => {
                config_path = Some(PathBuf::from(&other["--config=".len()..]))
            }
            "--trust" => cert = Some(next_val(&mut i)?),
            "--host" => host = next_val(&mut i)?,
            "--token" => token = next_val(&mut i)?,
            "--os" => os = next_val(&mut i)?.to_ascii_lowercase(),
            "--cap" => caps.push(next_val(&mut i)?.to_ascii_lowercase()),
            "--slots" => {
                slots = next_val(&mut i)?
                    .parse::<usize>()
                    .map_err(|_| "invalid --slots".to_string())?;
            }
            "--work-dir" => work_dir = PathBuf::from(next_val(&mut i)?),
            "--once" => once = true,
            "--relay-stdin" => relay_stdin = true,
            "--tailcat-helper" => tailcat_helper = Some(PathBuf::from(next_val(&mut i)?)),
            "--tailcat-helper-sha256" => tailcat_helper_sha256 = Some(next_val(&mut i)?),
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

    if model_source == "delegated" && (relay_stdin || cert.is_none()) {
        return Err(format!("--model-source delegated: {}", delegated_requirement()));
    }
    let relay_uri = if relay_stdin {
        let mut buf = String::new();
        std::io::stdin()
            .take(8193)
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read relay pairing from stdin: {e}"))?;
        let trimmed = buf.trim().to_string();
        if trimmed.is_empty() {
            return Err("--relay-stdin received empty input".into());
        }
        let uri = if trimmed.starts_with('{') {
            let v: Value = serde_json::from_str(&trimmed)
                .map_err(|e| format!("invalid relay stdin json: {e}"))?;
            v["pairing_url"]
                .as_str()
                .ok_or("relay stdin json missing pairing_url")?
                .to_string()
        } else {
            trimmed
        };
        Some(uri)
    } else {
        None
    };

    let mut host = host.trim().trim_end_matches('/').to_string();
    if relay_uri.is_none() {
        if host.is_empty() {
            return Err("missing --host <url> (or NOLA_WORKER_HOST)".into());
        }
        if !crate::verify_runtime::model::secure_endpoint(&host) {
            return Err("Remote workers require HTTPS. Generate a pairing command on the host.".into());
        }
        if token.trim().is_empty() {
            return Err("missing --token <nola_wrk_...> (or NOLA_WORKER_TOKEN)".into());
        }
    }
    if os != default_os_name() {
        return Err("Worker OS must match the local platform".into());
    }
    if caps.is_empty() {
        caps.push("default".to_string());
    }
    if !matches!(tasks.as_str(), "models" | "commands" | "all")
        || (cfg!(windows) && tasks != "models" && slots != 1)
    {
        return Err("Unsupported worker task permission".into());
    }
    if !(1..=32).contains(&slots) {
        return Err("Worker slots must be between 1 and 32".into());
    }
    match model_source.as_str() {
        "host" | "delegated" if config_path.is_some() => {
            return Err("--config requires --model-source worker".into())
        }
        "worker" | "host" | "delegated" => {}
        _ => return Err("--model-source must be host, worker or delegated".into()),
    }
    let pin = cert.map(|der| identity::pin(&mut host, der)).transpose()?;
    Ok(WorkerCliConfig {
        tasks,
        health: None,
        pin,
        model_source,
        config_path,
        host,
        token: token.trim().to_string(),
        os,
        caps,
        slots,
        work_dir,
        once,
        poll_ms,
        relay_uri,
        tailcat_helper,
        tailcat_helper_sha256,
    })
}

struct ActiveJob {
    id: String,
    cancelled: Arc<AtomicBool>,
}

// The heartbeat and lease renewal share the same cancellation flag. Slot
// ownership ends with the attempt, including early exits and runner failures.
type ActiveSlots = Mutex<BTreeMap<usize, ActiveJob>>;

struct BusySlotGuard<'a> {
    slots: &'a ActiveSlots,
    slot_id: usize,
}

impl<'a> BusySlotGuard<'a> {
    fn acquire(slots: &'a ActiveSlots, slot_id: usize, id: &str, cancelled: &Arc<AtomicBool>) -> Self {
        slots.lock().unwrap_or_else(|e| e.into_inner()).insert(slot_id, ActiveJob {
            id: id.to_owned(),
            cancelled: Arc::clone(cancelled),
        });
        Self { slots, slot_id }
    }
}

impl Drop for BusySlotGuard<'_> {
    fn drop(&mut self) {
        self.slots.lock().unwrap_or_else(|e| e.into_inner()).remove(&self.slot_id);
    }
}

pub(crate) fn handle_worker_cmd(args: &[String]) -> Result<u8, String> {
    if args.first().is_some_and(|s| !s.starts_with('-')) {
        return service::handle(args);
    }
    let paired;
    let args=if args.first().is_some_and(|s|s=="--pair"){
        paired=code::interactive(args)?;
        &paired[..]
    }else{args};
    let cfg = parse_worker_args(args)?;
    if cfg.relay_uri.is_some() {
        return run_relay_supervisor(cfg, Arc::new(AtomicBool::new(false)));
    }
    run_supervisor(cfg, Arc::new(AtomicBool::new(false)))
}

fn run_supervisor(mut cfg: WorkerCliConfig, stop_flag: Arc<AtomicBool>) -> Result<u8, String> {
    #[cfg(windows)]
    if cfg.tasks != "models" { windows_sandbox::check()?; }
    if cfg.model_source == "worker" && cfg.tasks != "commands" {
        runner::validate_config(&cfg)?;
    }
    fs::create_dir_all(&cfg.work_dir).map_err(|e| format!("failed to create work-dir: {e}"))?;
    let client = identity::client(cfg.pin.as_ref(), Duration::from_secs(60))?;
    if cfg.pin.is_some() {
        identity::authenticate(&client, &mut cfg)?;
    }
    #[cfg(unix)]
    reap_abandoned_attempts(&cfg.work_dir);
    let active_slots = Arc::new(ActiveSlots::default());

    #[cfg(unix)]
    if cfg.health.is_none() {
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            signal_hook::flag::register(signal, Arc::clone(&stop_flag))
                .map_err(|e| e.to_string())?;
        }
    }
    send_heartbeat(&client, &cfg, 0)?;

    // Keep node heartbeat alive during long builds so the node never appears
    // falsely offline after DEFAULT_NODE_TTL_MS (45s) and always reports live busy_slots.
    let hb_stop = Arc::clone(&stop_flag);
    let hb_active = Arc::clone(&active_slots);
    let hb_client = client.clone();
    let hb_cfg = cfg.clone();
    let hb_handle = std::thread::spawn(move || {
        let mut last = Instant::now();
        let mut reported = 0;
        while !hb_stop.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(250));
            if hb_stop.load(Ordering::Acquire) { break; }
            let busy = hb_active.lock().unwrap_or_else(|e| e.into_inner()).len();
            let interval = if busy != reported { 1_000 } else { HEARTBEAT_INTERVAL_MS };
            if last.elapsed() < Duration::from_millis(interval) { continue; }
            // Never hold the slot registry while waiting for the network.
            if let Ok(reply) = send_heartbeat(&hb_client, &hb_cfg, busy) {
                reported = busy;
                if let Some(ids) = reply["cancel_job_ids"].as_array().filter(|ids| !ids.is_empty()) {
                    let slots = hb_active.lock().unwrap_or_else(|e| e.into_inner());
                    for job in slots.values() {
                        if ids.iter().any(|id| id.as_str() == Some(&job.id)) {
                            job.cancelled.store(true, Ordering::Release);
                        }
                    }
                }
            }
            last = Instant::now();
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
    hb_handle.thread().unpark();
    let _ = hb_handle.join();
    result.map(|()| 0)
}

fn run_slot_loop(
    client: &Client,
    cfg: &WorkerCliConfig,
    slot_id: usize,
    active_slots: &ActiveSlots,
    stop_flag: &Arc<AtomicBool>,
) -> Result<(), String> {
    while !stop_flag.load(Ordering::Acquire) {
        let result = pull_job(client, cfg, slot_id).and_then(|job| {
            if let Some(job) = job {
                execute_slot_job(client, cfg, slot_id, &job, active_slots, stop_flag)?;
                Ok(true)
            } else {
                Ok(false)
            }
        });
        if cfg.once {
            return result.map(|_| ());
        }
        match result {
            Ok(true) => continue,
            Ok(false) => {}
            Err(error) => eprintln!("Worker slot {slot_id}: {error}"),
        }
        let mut remaining = cfg.poll_ms;
        while remaining > 0 && !stop_flag.load(Ordering::Acquire) {
            let step = remaining.min(250);
            std::thread::sleep(Duration::from_millis(step));
            remaining -= step;
        }
    }
    Ok(())
}

fn send_heartbeat(
    client: &Client,
    cfg: &WorkerCliConfig,
    busy_slots: usize,
) -> Result<Value, String> {
    let url = format!("{}/api/workers/heartbeat", cfg.host);
    let resp = client
        .post(&url)
        .timeout(Duration::from_secs(5))
        .bearer_auth(&cfg.token)
        .json(&json!({
            "capabilities": cfg.caps,
            "task_scope": cfg.tasks,
            "command_sandbox": if cfg!(windows) && cfg.tasks!="models" {Some("srt-win-v1")}else{None},
            "model_source": cfg.model_source,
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
    if val["node"]["os"] != cfg.os {
        return Err("Worker token is registered for a different operating system".into());
    }
    if let Some(path) = &cfg.health {
        let _ = nola_store::atomic_write_restricted(
            path,
            &serde_json::to_vec(&json!({"at":nola_types::now_ms(),"busy":busy_slots})).unwrap(),
        );
    }
    Ok(val)
}

fn pull_job(
    client: &Client,
    cfg: &WorkerCliConfig,
    slot_id: usize,
) -> Result<Option<Value>, String> {
    let url = format!("{}/api/workers/jobs/pull", cfg.host);
    let resp = client
        .post(&url)
        .bearer_auth(&cfg.token)
        .json(&json!({
            "slot_id": slot_id,
            "lease_protocol": 2,
            "question_protocol": 1,
            "runner_protocol": if cfg.model_source=="delegated"{3}else if cfg.pin.is_some(){2}else{1},
            "model_source": cfg.model_source,
            "task_scope":cfg.tasks,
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
    const BUNDLE_NAME: &str = "snapshot.bundle";
    let bundle_path = slot_dir.join(BUNDLE_NAME);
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
    let bytes = resp
        .bytes()
        .map_err(|e| format!("bundle read failed: {e}"))?;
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

    // Both Git commands run with -C repo. A verbatim Windows path (\\?\C:\...)
    // in the fetch URL position can be interpreted as an SSH remote.
    let bundle_str = format!("../{BUNDLE_NAME}");
    let fetch_ref =
        resolve_bundle_head_ref(&repo_dir, &bundle_str).unwrap_or_else(|| "HEAD".to_string());
    run_git_local(&repo_dir, &["fetch", "--force", &bundle_str, &fetch_ref])?;
    run_git_local(&repo_dir, &["checkout", "--force", "FETCH_HEAD"])?;
    Ok(repo_dir)
}

fn resolve_bundle_head_ref(dir: &Path, bundle_path: &str) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.env_clear()
        .envs(clean_subprocess_env(dir))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .stdin(Stdio::null());
    nola_tools::process_util::hide_console_window(&mut cmd);
    let out = cmd
        .arg("-C")
        .arg(dir)
        .args(["bundle", "list-heads", bundle_path])
        .output()
        .ok()?;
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

fn run_git_local(dir: &Path, args: &[&str]) -> Result<(), String> {
    let mut cmd = Command::new("git");
    cmd.env_clear()
        .envs(clean_subprocess_env(dir))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .stdin(Stdio::null());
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

fn renew_during_job(
    client: &Client,
    cfg: &WorkerCliConfig,
    job_id: &str,
    lease: Option<&str>,
    timeout: Duration,
) -> (
    Arc<AtomicBool>,
    Arc<AtomicBool>,
    std::thread::JoinHandle<()>,
) {
    let done = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let renew_done = Arc::clone(&done);
    let renew_cancelled = Arc::clone(&cancelled);
    let renew_client = client.clone();
    let renew_cfg = cfg.clone();
    let renew_job_id = job_id.to_string();

    let renew_lease = lease.map(str::to_owned);
    let renew_handle = std::thread::spawn(move || {
        let start = Instant::now();
        let mut last_renew = start;
        while !renew_done.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(250));
            if renew_done.load(Ordering::Acquire) {
                break;
            }
            if start.elapsed() >= timeout + Duration::from_secs(1) {
                renew_cancelled.store(true, Ordering::Release);
                break;
            }
            if last_renew.elapsed() < Duration::from_millis(JOB_RENEW_INTERVAL_MS) {
                continue;
            }
            last_renew = Instant::now();
            let url = format!("{}/api/workers/jobs/{renew_job_id}/renew", renew_cfg.host);
            let active = renew_client
                .post(&url)
                .timeout(Duration::from_secs(5))
                .bearer_auth(&renew_cfg.token)
                .json(&json!({ "lease_id": renew_lease }))
                .send()
                .and_then(|r| r.error_for_status())
                .and_then(|r| r.json::<Value>())
                .is_ok_and(|v| v["cancel"] == false);
            if !active {
                renew_cancelled.store(true, Ordering::Release);
                break;
            }
        }
    });

    (done, cancelled, renew_handle)
}

const ATTEMPT_PREFIX: &str = "nola-attempt-v1-";
const ATTEMPT_LOCK: &str = ".nola-runner-v1.lock";

#[cfg(unix)]
fn reap_abandoned_attempts(root: &Path) {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let owned = |path: &Path| {
        path.symlink_metadata().is_ok_and(|m| {
            m.is_dir() && m.uid() == unsafe { libc::geteuid() } && m.mode() & 0o022 == 0
        })
    };
    let slots = root.join("slots");
    if !owned(root) || !owned(&slots) {
        return;
    }
    for i in 0..32 {
        let slot = slots.join(format!("slot-{i}"));
        if !owned(&slot) {
            continue;
        }
        let Ok(entries) = fs::read_dir(slot) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !name.strip_prefix(ATTEMPT_PREFIX).is_some_and(|suffix| {
                suffix.len() == 16 && suffix.bytes().all(|c| c.is_ascii_alphanumeric())
            }) {
                continue;
            }
            let path = entry.path();
            if !owned(&path) {
                continue;
            }
            let marker = path.join(ATTEMPT_LOCK);
            if !marker.symlink_metadata().is_ok_and(|m| {
                m.is_file() && m.nlink() == 1 && m.uid() == unsafe { libc::geteuid() }
            }) {
                continue;
            }
            let Ok(lock) = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(marker)
            else {
                continue;
            };
            if lock.try_lock().is_err() {
                continue;
            }
            let mut tag = String::new();
            if (&lock).take(128).read_to_string(&mut tag).is_ok()
                && tag == format!("nola worker scratch v1 {name}")
            {
                if let Err(error) = fs::remove_dir_all(path) {
                    eprintln!("Worker cleanup failed: {error}");
                }
            }
        }
    }
}

fn execute_slot_job(
    client: &Client,
    cfg: &WorkerCliConfig,
    slot_id: usize,
    job: &Value,
    active_slots: &ActiveSlots,
    stop: &AtomicBool,
) -> Result<(), String> {
    let is_model = job["command"].is_null() && job["model_source"].is_string();
    if (cfg.tasks == "models" && !is_model) || (cfg.tasks == "commands" && is_model) {
        return Err("Task exceeds local worker permissions".into());
    }
    let id = job["job_id"].as_str().ok_or("Missing job ID")?;
    let lease = job["lease_id"]
        .as_str()
        .ok_or("A fenced lease is required")?;
    let timeout = Duration::from_secs(
        job["hard_timeout_sec"]
            .as_u64()
            .filter(|n| *n > 0)
            .unwrap_or(600)
            .min(3600),
    );
    let (done, cancelled, renewal) = renew_during_job(
        client,
        cfg,
        id,
        Some(lease),
        timeout + Duration::from_secs(120),
    );
    let _busy = BusySlotGuard::acquire(active_slots, slot_id, id, &cancelled);
    let result = (|| {
        if job["target_os"] != "any" && job["target_os"] != cfg.os {
            return Err("Worker OS mismatch".to_owned());
        }
        let dir = cfg.work_dir.join("slots").join(format!("slot-{slot_id}"));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let dir = dir.canonicalize().map_err(|e| e.to_string())?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(ATTEMPT_PREFIX).rand_bytes(16);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let scratch = builder.tempdir_in(&dir).map_err(|e| e.to_string())?;
        use std::io::Write;
        let mut lock =
            fs::File::create_new(scratch.path().join(ATTEMPT_LOCK)).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| e.to_string())?;
        let name = scratch.path().file_name().unwrap().to_string_lossy();
        write!(lock, "nola worker scratch v1 {name}").map_err(|e| e.to_string())?;
        let home = scratch.path().join("home");
        fs::create_dir(&home).map_err(|e| e.to_string())?;
        let run = job["run_id"].as_str().ok_or("Missing run ID")?;
        let epoch = job["epoch"].as_u64().ok_or("Missing epoch")?;
        let repo = download_and_checkout_bundle(client, cfg, run, epoch, scratch.path())?;
        if cancelled.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
            return Err("Worker stopped".into());
        }
        let renewal = client
            .post(format!("{}/api/workers/jobs/{id}/renew", cfg.host))
            .timeout(Duration::from_secs(5))
            .bearer_auth(&cfg.token)
            .json(&json!({"lease_id":lease}))
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.json::<Value>())
            .map_err(|_| "Lease renewal failed")?;
        if renewal["cancel"] != false {
            cancelled.store(true, Ordering::Release);
            return Err("Cancelled".into());
        }
        let mut result = runner::run(cfg, job, &repo, &home, timeout, &cancelled, stop, questions::Transport::Http(client))?;
        let (screenshots, notes) = screenshot::collect_compressed_screenshots(&home);
        for note in notes {
            if !result.summary.is_empty() {
                result.summary.push_str(" | ");
            }
            result.summary.push_str(&note);
        }
        for (name, mime, data) in result.artifacts(slot_id, &cfg.os) {
            if cancelled.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
                return Err("Worker stopped".into());
            }
            upload_blob(client, cfg, id, Some(lease), &name, mime, data)?;
        }
        for (name, mime, data) in screenshots {
            if cancelled.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
                return Err("Worker stopped".into());
            }
            upload_blob(client, cfg, id, Some(lease), &name, mime, &data)?;
        }
        Ok(result)
    })();
    done.store(true, Ordering::Release);
    renewal.thread().unpark();
    let _ = renewal.join();
    if cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    if stop.load(Ordering::Acquire) {
        return complete_job(
            client,
            cfg,
            id,
            Some(lease),
            "cancelled",
            None,
            "Worker stopping",
        );
    }
    match result {
        Ok(out) => complete_job(
            client,
            cfg,
            id,
            Some(lease),
            if out.code == Some(0) {
                "completed"
            } else {
                "failed"
            },
            out.code,
            &out.summary,
        ),
        Err(e) => complete_job(client, cfg, id, Some(lease), "failed", Some(-1), &e),
    }
}

fn upload_blob(
    client: &Client,
    cfg: &WorkerCliConfig,
    job_id: &str,
    lease: Option<&str>,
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
            "lease_id": lease,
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
    lease: Option<&str>,
    status: &str,
    exit_code: Option<i32>,
    summary: &str,
) -> Result<(), String> {
    let url = format!("{}/api/workers/jobs/{job_id}/complete", cfg.host);
    let resp = client
        .post(&url)
        .bearer_auth(&cfg.token)
        .json(&json!({
            "lease_id": lease,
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

fn checkout_bundle_from_file(bundle_path: &Path, slot_dir: &Path) -> Result<PathBuf, String> {
    let repo_dir = slot_dir.join("repo");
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
    let bundle_name = bundle_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("snapshot.bundle");
    let bundle_str = format!("../{bundle_name}");
    let fetch_ref =
        resolve_bundle_head_ref(&repo_dir, &bundle_str).unwrap_or_else(|| "HEAD".to_string());
    run_git_local(&repo_dir, &["fetch", "--force", &bundle_str, &fetch_ref])?;
    run_git_local(&repo_dir, &["checkout", "--force", "FETCH_HEAD"])?;
    Ok(repo_dir)
}

fn run_relay_supervisor(cfg: WorkerCliConfig, stop_flag: Arc<AtomicBool>) -> Result<u8, String> {
    #[cfg(windows)]
    if cfg.tasks != "models" {
        windows_sandbox::check()?;
    }
    fs::create_dir_all(&cfg.work_dir).map_err(|e| format!("failed to create work-dir: {e}"))?;
    let raw_uri = cfg
        .relay_uri
        .as_deref()
        .ok_or_else(|| "missing relay pairing URI".to_string())?;
    let relay = Arc::new(relay_worker::WorkerRelayClient::connect_from_uri(
        raw_uri,
        cfg.tailcat_helper.clone(),
        cfg.tailcat_helper_sha256.clone(),
    )?);
    #[cfg(unix)]
    reap_abandoned_attempts(&cfg.work_dir);

    #[cfg(unix)]
    {
        for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
            signal_hook::flag::register(signal, Arc::clone(&stop_flag))
                .map_err(|e| e.to_string())?;
        }
    }

    let (dispatch_tx, dispatch_rx) = std::sync::mpsc::channel::<Value>();
    relay.session.set_dispatch_listener(dispatch_tx);

    let active_slots = Arc::new(ActiveSlots::default());
    relay.heartbeat(&cfg.caps, &cfg.tasks, &cfg.model_source, cfg.slots, 0)?;

    let hb_stop = Arc::clone(&stop_flag);
    let hb_active = Arc::clone(&active_slots);
    let hb_relay = Arc::clone(&relay);
    let hb_cfg = cfg.clone();
    let hb_handle = std::thread::spawn(move || {
        let mut last = Instant::now();
        let mut reported = 0usize;
        while !hb_stop.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(250));
            if hb_stop.load(Ordering::Acquire) {
                break;
            }
            let busy = hb_active.lock().unwrap_or_else(|e| e.into_inner()).len();
            let interval = if busy != reported { 1_000 } else { HEARTBEAT_INTERVAL_MS };
            if last.elapsed() < Duration::from_millis(interval) {
                continue;
            }
            if let Ok(reply) = hb_relay.heartbeat(
                &hb_cfg.caps,
                &hb_cfg.tasks,
                &hb_cfg.model_source,
                hb_cfg.slots,
                busy,
            ) {
                reported = busy;
                if let Some(ids) = reply["cancel_job_ids"].as_array().filter(|ids| !ids.is_empty()) {
                    let slots = hb_active.lock().unwrap_or_else(|e| e.into_inner());
                    for job in slots.values() {
                        if ids.iter().any(|id| id.as_str() == Some(&job.id)) {
                            job.cancelled.store(true, Ordering::Release);
                        }
                    }
                }
            }
            last = Instant::now();
        }
    });

    let mut run_result = Ok(());
    while !stop_flag.load(Ordering::Acquire) {
        match relay.pull_job(0, &cfg.model_source, &cfg.tasks) {
            Ok(Some(job)) => {
                if let Err(e) = execute_relay_slot_job(&relay, &cfg, 0, &job, &active_slots, &stop_flag) {
                    eprintln!("Relay worker slot 0: {e}");
                    if cfg.once {
                        run_result = Err(e);
                        break;
                    }
                }
                if cfg.once {
                    break;
                }
                continue;
            }
            Ok(None) => {
                if cfg.once {
                    break;
                }
            }
            Err(e) => {
                eprintln!("Relay worker pull error: {e}");
                if cfg.once {
                    run_result = Err(e);
                    break;
                }
            }
        }
        // Wait for either instant `jobs.dispatch` wakeup or poll_ms timeout.
        let wait = Duration::from_millis(cfg.poll_ms.min(2000));
        let _ = dispatch_rx.recv_timeout(wait);
    }

    stop_flag.store(true, Ordering::Release);
    hb_handle.thread().unpark();
    let _ = hb_handle.join();
    relay.session.stop();
    run_result.map(|()| 0)
}

fn execute_relay_slot_job(
    relay: &Arc<relay_worker::WorkerRelayClient>,
    cfg: &WorkerCliConfig,
    slot_id: usize,
    job: &Value,
    active_slots: &ActiveSlots,
    stop: &AtomicBool,
) -> Result<(), String> {
    let is_model = job["command"].is_null() && job["model_source"].is_string();
    if (cfg.tasks == "models" && !is_model) || (cfg.tasks == "commands" && is_model) {
        return Err("Task exceeds local worker permissions".into());
    }
    let id = job["job_id"].as_str().ok_or("Missing job ID")?;
    let lease = job["lease_id"]
        .as_str()
        .ok_or("A fenced lease is required")?;
    let timeout = Duration::from_secs(
        job["hard_timeout_sec"]
            .as_u64()
            .filter(|n| *n > 0)
            .unwrap_or(600)
            .min(3600),
    );
    let done = Arc::new(AtomicBool::new(false));
    let cancelled = Arc::new(AtomicBool::new(false));
    let renew_done = Arc::clone(&done);
    let renew_cancelled = Arc::clone(&cancelled);
    let renew_relay = Arc::clone(relay);
    let renew_job_id = id.to_string();
    let renew_lease = lease.to_string();
    let renew_handle = std::thread::spawn(move || {
        let start = Instant::now();
        let mut last = start;
        while !renew_done.load(Ordering::Acquire) {
            std::thread::park_timeout(Duration::from_millis(250));
            if renew_done.load(Ordering::Acquire) {
                break;
            }
            if start.elapsed() >= timeout + Duration::from_secs(120) {
                renew_cancelled.store(true, Ordering::Release);
                break;
            }
            if last.elapsed() < Duration::from_millis(JOB_RENEW_INTERVAL_MS) {
                continue;
            }
            last = Instant::now();
            let active = renew_relay
                .renew_job(&renew_job_id, &renew_lease)
                .is_ok_and(|v| v["cancel"] == false);
            if !active {
                renew_cancelled.store(true, Ordering::Release);
                break;
            }
        }
    });

    let _busy = BusySlotGuard::acquire(active_slots, slot_id, id, &cancelled);
    let result = (|| {
        if job["target_os"] != "any" && job["target_os"] != cfg.os {
            return Err("Worker OS mismatch".to_owned());
        }
        let dir = cfg.work_dir.join("slots").join(format!("slot-{slot_id}"));
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let dir = dir.canonicalize().map_err(|e| e.to_string())?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(ATTEMPT_PREFIX).rand_bytes(16);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let scratch = builder.tempdir_in(&dir).map_err(|e| e.to_string())?;
        use std::io::Write;
        let mut lock =
            fs::File::create_new(scratch.path().join(ATTEMPT_LOCK)).map_err(|e| e.to_string())?;
        lock.try_lock().map_err(|e| e.to_string())?;
        let name = scratch.path().file_name().unwrap().to_string_lossy();
        write!(lock, "nola worker scratch v1 {name}").map_err(|e| e.to_string())?;
        let home = scratch.path().join("home");
        fs::create_dir(&home).map_err(|e| e.to_string())?;
        let run = job["run_id"].as_str().ok_or("Missing run ID")?;
        let epoch = job["epoch"].as_u64().ok_or("Missing epoch")?;
        let bundle_path = scratch.path().join("snapshot.bundle");
        relay.download_bundle_hybrid(run, epoch, id, lease, &bundle_path)?;
        let repo = checkout_bundle_from_file(&bundle_path, scratch.path())?;
        if cancelled.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
            return Err("Worker stopped".into());
        }
        let mut out = runner::run(cfg, job, &repo, &home, timeout, &cancelled, stop, questions::Transport::Relay(relay))?;
        let (screenshots, notes) = screenshot::collect_compressed_screenshots(&home);
        for note in notes {
            if !out.summary.is_empty() {
                out.summary.push_str(" | ");
            }
            out.summary.push_str(&note);
        }
        for (name, mime, data) in out.artifacts(slot_id, &cfg.os) {
            if cancelled.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
                return Err("Worker stopped".into());
            }
            relay.upload_blob(id, lease, &name, mime, data)?;
        }
        for (name, mime, data) in screenshots {
            if cancelled.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
                return Err("Worker stopped".into());
            }
            relay.upload_blob(id, lease, &name, mime, &data)?;
        }
        Ok(out)
    })();

    done.store(true, Ordering::Release);
    renew_handle.thread().unpark();
    let _ = renew_handle.join();
    if cancelled.load(Ordering::Acquire) {
        return Ok(());
    }
    if stop.load(Ordering::Acquire) {
        return relay.complete_job(id, lease, "cancelled", None, "Worker stopping");
    }
    match result {
        Ok(out) => relay.complete_job(
            id,
            lease,
            if out.code == Some(0) {
                "completed"
            } else {
                "failed"
            },
            out.code,
            &out.summary,
        ),
        Err(e) => relay.complete_job(id, lease, "failed", Some(-1), &e),
    }
}
