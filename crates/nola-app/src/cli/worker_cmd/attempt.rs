// SPDX-License-Identifier: AGPL-3.0-only
//! One attempt of one leased job. The same steps for a host that is reached
//! directly and one that is reached through a relay.

use std::sync::mpsc::{Receiver, RecvTimeoutError};

use super::*;

const RENEW_EVERY: Duration = Duration::from_secs(3);
/// How long an attempt goes on while the host does not answer. A host that
/// restarts, or a laptop that wakes up, must not cost an hour of work. The lease
/// stays fenced: when the job went to another worker meanwhile, the host refuses.
const PATIENCE: Duration = Duration::from_secs(10 * 60);
/// Time for a project or a result on a slow connection.
const TRANSFER_TIMEOUT: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy)]
pub(super) enum Link<'a> { Http(&'a Client), Relay(&'a Arc<relay_worker::WorkerRelayClient>) }

pub(super) enum Problem {
    /// The host answered no: asking again does not help.
    Refused(String),
    /// No usable answer. The host may not have seen the request.
    NoAnswer(String),
}

impl Problem {
    pub(super) fn text(self) -> String { match self { Self::Refused(text) | Self::NoAnswer(text) => text } }
}

/// Send one request to a host over HTTP and tell a refusal from a missing answer.
pub(super) fn post(client: &Client, cfg: &WorkerCliConfig, path: &str, body: &Value, timeout: Duration) -> Result<Value, Problem> {
    let reply = client.post(format!("{}{path}", cfg.host)).timeout(timeout).bearer_auth(&cfg.token).json(body).send()
        .map_err(|_| Problem::NoAnswer(messages::request().into()))?;
    let status = reply.status();
    let text = || format!("{} (HTTP {})", messages::request(), status.as_u16());
    if status.is_success() { return reply.json().map_err(|_| Problem::NoAnswer(text())); }
    Err(if status.is_server_error() || matches!(status.as_u16(), 408 | 425 | 429) { Problem::NoAnswer(text()) } else { Problem::Refused(text()) })
}

/// The job, its lease, and what became of it.
struct Lease<'a> {
    link: Link<'a>,
    cfg: &'a WorkerCliConfig,
    job: &'a str,
    id: &'a str,
    /// The run was cancelled, or the lease is lost. Everything of this attempt stops.
    over: &'a AtomicBool,
    lost: AtomicBool,
    /// The result is on its way. From here on only the host's answer to it counts.
    reporting: AtomicBool,
}

impl Lease<'_> {
    fn send(&self, action: &str, mut body: Value, timeout: Duration) -> Result<Value, Problem> {
        body["lease_id"] = json!(self.id);
        match self.link {
            Link::Http(client) => post(client, self.cfg, &format!("/api/workers/jobs/{}/{action}", self.job), &body, timeout),
            Link::Relay(relay) => {
                body["job_id"] = json!(self.job);
                relay.ask(match action { "renew" => "worker.renew", "blobs" => "worker.upload_blob", _ => "worker.complete" }, body, timeout)
            }
        }
    }

    /// True while this worker owns the job.
    fn renew(&self) -> Result<bool, Problem> {
        Ok(self.send("renew", json!({}), Duration::from_secs(10))?["cancel"] == false)
    }

    /// Keep the lease until the attempt ends. Runs next to it.
    fn keep(&self, limit: Duration, ended: Receiver<()>) {
        let started = Instant::now();
        let (mut confirmed, mut pause) = (started, RENEW_EVERY);
        while ended.recv_timeout(pause) == Err(RecvTimeoutError::Timeout) {
            if started.elapsed() >= limit { return self.over.store(true, Ordering::Release); }
            pause = RENEW_EVERY;
            match self.renew() {
                Ok(true) => confirmed = Instant::now(),
                Ok(false) => return self.over.store(true, Ordering::Release),
                Err(Problem::Refused(_)) if self.reporting.load(Ordering::Acquire) => {}
                Err(Problem::NoAnswer(_)) if confirmed.elapsed() < PATIENCE => pause = Duration::from_secs(1),
                Err(_) => {
                    self.lost.store(true, Ordering::Release);
                    return self.over.store(true, Ordering::Release);
                }
            }
        }
    }

    /// Repeat a request that got no answer for as long as the lease is kept.
    fn persistently(&self, action: &str, body: Value, timeout: Duration) -> Result<Value, Problem> {
        let mut pause = Duration::from_millis(500);
        loop {
            match self.send(action, body.clone(), timeout) {
                Err(Problem::NoAnswer(_)) if !self.over.load(Ordering::Acquire) => {
                    std::thread::sleep(pause);
                    pause = (pause * 2).min(Duration::from_secs(10));
                }
                answer => return answer,
            }
        }
    }

    fn upload(&self, name: &str, content_type: &str, bytes: &[u8]) -> Result<(), String> {
        self.persistently("blobs", json!({
            "name": name, "content_type": content_type, "data_base64": base64::engine::general_purpose::STANDARD.encode(bytes),
        }), TRANSFER_TIMEOUT).map(|_| ()).map_err(Problem::text)
    }

    fn report(&self, status: &str, exit_code: Option<i32>, summary: &str) -> Result<(), String> {
        self.reporting.store(true, Ordering::Release);
        match self.persistently("complete", json!({"status": status, "exit_code": exit_code, "summary": summary}), Duration::from_secs(20)) {
            Ok(_) => Ok(()),
            // A cancellation can win against the result.
            Err(Problem::Refused(_)) if matches!(self.renew(), Ok(false)) => Ok(()),
            Err(problem) => Err(problem.text()),
        }
    }
}

fn fetch_project(link: Link<'_>, cfg: &WorkerCliConfig, job: &Value, lease: &str, scratch: &Path) -> Result<PathBuf, String> {
    let run = job["run_id"].as_str().ok_or("Missing run ID")?;
    let epoch = job["epoch"].as_u64().ok_or("Missing epoch")?;
    let bundle = scratch.join("snapshot.bundle");
    let fetch = || match link {
        Link::Http(client) => {
            let mut reply = client.get(format!("{}/api/workers/snaps/{run}/{epoch}.bundle", cfg.host))
                .timeout(TRANSFER_TIMEOUT).bearer_auth(&cfg.token).send().map_err(|e| format!("bundle fetch failed: {e}"))?;
            if !reply.status().is_success() { return Err(format!("bundle fetch returned {}", reply.status())); }
            let mut file = fs::File::create(&bundle).map_err(|e| format!("bundle write failed: {e}"))?;
            reply.copy_to(&mut file).map(|_| ()).map_err(|e| format!("bundle read failed: {e}"))
        }
        Link::Relay(relay) => relay.download_bundle_hybrid(run, epoch, job["job_id"].as_str().unwrap_or_default(), lease, &bundle),
    };
    fetch().or_else(|_| { std::thread::sleep(Duration::from_secs(1)); fetch() })?;
    checkout_bundle_from_file(&bundle, scratch)
}

/// A private folder for one attempt. The lock tells a later start whether it is still in use.
fn scratch_folder(cfg: &WorkerCliConfig, slot: usize) -> Result<(tempfile::TempDir, fs::File), String> {
    use std::io::Write;
    let dir = cfg.work_dir.join("slots").join(format!("slot-{slot}"));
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
    let mut lock = fs::File::create_new(scratch.path().join(ATTEMPT_LOCK)).map_err(|e| e.to_string())?;
    lock.try_lock().map_err(|e| e.to_string())?;
    let name = scratch.path().file_name().unwrap().to_string_lossy();
    write!(lock, "nola worker scratch v1 {name}").map_err(|e| e.to_string())?;
    Ok((scratch, lock))
}

pub(super) fn execute(
    link: Link<'_>, cfg: &WorkerCliConfig, slot: usize, job: &Value, active: &ActiveSlots, stop: &AtomicBool,
) -> Result<(), String> {
    let is_model = job["command"].is_null() && job["model_source"].is_string();
    if (cfg.tasks == "models" && !is_model) || (cfg.tasks == "commands" && is_model) {
        return Err("Task exceeds local worker permissions".into());
    }
    let id = job["job_id"].as_str().ok_or("Missing job ID")?;
    let lease_id = job["lease_id"].as_str().ok_or("A fenced lease is required")?;
    let timeout = Duration::from_secs(job["hard_timeout_sec"].as_u64().filter(|n| *n > 0).unwrap_or(600).min(3600));
    let over = Arc::new(AtomicBool::new(false));
    let _busy = BusySlotGuard::acquire(active, slot, id, &over);
    let lease = Lease { link, cfg, job: id, id: lease_id, over: &over, lost: AtomicBool::new(false), reporting: AtomicBool::new(false) };
    let halted = || over.load(Ordering::Acquire) || stop.load(Ordering::Acquire);

    std::thread::scope(|scope| {
        // Dropped when the attempt is over, which ends the renewal.
        let (_running, ended) = std::sync::mpsc::channel::<()>();
        let kept = &lease;
        // Beyond the time of the task: the project and the result need time as well.
        scope.spawn(move || kept.keep(timeout + PATIENCE, ended));

        let result = (|| {
            if job["target_os"] != "any" && job["target_os"] != cfg.os { return Err("Worker OS mismatch".to_owned()); }
            let (scratch, _lock) = scratch_folder(cfg, slot)?;
            let home = scratch.path().join("home");
            fs::create_dir(&home).map_err(|e| e.to_string())?;
            let project = worker_project(cfg, job, scratch.path(), || fetch_project(link, cfg, job, lease_id, scratch.path()))?;
            // The download can take long. Do not start work that was cancelled meanwhile.
            if halted() || matches!(lease.renew(), Ok(false) | Err(Problem::Refused(_))) { return Err("Worker stopped".into()); }
            let transport = match link { Link::Http(client) => questions::Transport::Http(client), Link::Relay(relay) => questions::Transport::Relay(relay) };
            let mut outcome = runner::run(cfg, job, &project, &home, timeout, &over, stop, transport)?;
            let (screenshots, notes) = screenshot::collect_compressed_screenshots(&home);
            for note in notes {
                if !outcome.summary.is_empty() { outcome.summary.push_str(" | "); }
                outcome.summary.push_str(&note);
            }
            let files = outcome.artifacts(slot, &cfg.os).into_iter()
                .chain(screenshots.iter().map(|(name, mime, data)| (name.clone(), *mime, data.as_slice())));
            for (name, mime, data) in files {
                if halted() { return Err("Worker stopped".into()); }
                lease.upload(&name, mime, data)?;
            }
            Ok((outcome.code, outcome.summary))
        })();

        if lease.lost.load(Ordering::Acquire) { return Err(messages::lease_lost().into()); }
        if over.load(Ordering::Acquire) { return Ok(()); }
        // Hand the job back, so that another worker can take it. An older host records a failure.
        if stop.load(Ordering::Acquire) { return lease.report("released", None, "Worker stopping"); }
        match result {
            Ok((code, summary)) => lease.report(if code == Some(0) { "completed" } else { "failed" }, code, &summary),
            Err(error) => lease.report("failed", Some(-1), &error),
        }
    })
}

/// Pause between two looks for work. Grows while the host cannot be reached.
pub(super) struct Pace { base: Duration, failures: u32, shown: String }

impl Pace {
    pub(super) fn new(cfg: &WorkerCliConfig) -> Self { Self { base: Duration::from_millis(cfg.poll_ms), failures: 0, shown: String::new() } }

    pub(super) fn answered(&mut self) -> Duration {
        self.failures = 0;
        self.shown.clear();
        self.base
    }

    /// Report a problem once, not with every look.
    pub(super) fn failed(&mut self, slot: usize, error: String) -> Duration {
        if self.shown != error { eprintln!("Worker slot {slot}: {error}"); self.shown = error; }
        self.failures += 1;
        (self.base * (1 << self.failures.min(5))).min(Duration::from_secs(20)).max(self.base)
    }
}
