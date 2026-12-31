// SPDX-License-Identifier: AGPL-3.0-only
//! Single-job subprocess. Private pipes carry the initial request, optional
//! bounded clarifications, and one result. EOF remains the parent-death signal.
use super::*;
use crate::verify_runtime::envelope::{Grant, Recipient};
use std::io::Write;
use zeroize::Zeroize;

#[derive(Default)]
struct CommandOutput {
    log: Vec<u8>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl CommandOutput {
    fn capture(&mut self, bytes: &[u8], diagnostic: bool) {
        let room = MAX_CAPTURED_OUTPUT_BYTES.saturating_sub(self.log.len());
        self.log.extend_from_slice(&bytes[..bytes.len().min(room)]);
        // Only retain enough of each stream for the 1024-character summary.
        let preview = if diagnostic { &mut self.stderr } else { &mut self.stdout };
        let room = 4096usize.saturating_sub(preview.len());
        preview.extend_from_slice(&bytes[..bytes.len().min(room)]);
    }

    fn summary(&self, code: Option<i32>) -> String {
        // A successful tool's result is stdout. The downloadable log always
        // includes stderr, including toolchain cache diagnostics on macOS.
        let output = if code != Some(0) && !self.stderr.is_empty() { &self.stderr } else { &self.stdout };
        String::from_utf8_lossy(output).trim().chars().take(1024).collect()
    }
}

fn spawn_bounded_pipe_reader<R: Read + Send + 'static>(
    mut reader: R,
    sink: Arc<Mutex<CommandOutput>>,
    diagnostic: bool,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut chunk = [0u8; 8192];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => sink.lock().unwrap().capture(&chunk[..n], diagnostic),
                Err(_) => break,
            }
        }
    })
}

// The host supplies the command, never the local sandbox policy.
fn verification_command(
    command: &str,
    repo: &Path,
    home: &Path,
    job: &Value,
    #[cfg(windows)] env: &std::collections::BTreeMap<String, String>,
    #[cfg(windows)] guard: &mut Option<windows_sandbox::Session>,
) -> Result<Command, String> {
    let repo = repo.canonicalize().map_err(|e| e.to_string())?;
    let home = home.canonicalize().map_err(|e| e.to_string())?;
    let mut writable = vec![home.clone()];
    if job["access"] == "read_write" && job["mode"] == "agent_loop" {
        for path in job["touch_paths"].as_array().ok_or("missing touch paths")? {
            let rel = nola_engine::normalize_rel_path(path.as_str().ok_or("invalid touch path")?)?;
            let full = repo.join(&rel);
            if full.canonicalize().map_err(|e| e.to_string())? != full
                || nola_engine::verify_gate::is_hard_protected_rel_path(&rel)
            {
                return Err("unsafe touch path".into());
            }
            writable.push(full);
        }
    } else if job["access"] != "read_only" {
        return Err("unsupported access mode".into());
    }
    #[cfg(target_os = "macos")]
    {
        // The /usr/bin developer tool shims consult the system license receipt
        // even for git. Some /System frameworks resolve into /Library/Apple.
        let mut profile = String::from(
            r#"(version 1)
(allow default)
(deny network* file-write* file-read-data)
(allow file-read-data (literal "/") (subpath "/System") (subpath "/usr") (subpath "/bin")
 (subpath "/sbin") (subpath "/Library/Developer") (subpath "/Applications/Xcode.app")
 (literal "/Library/Preferences/com.apple.dt.Xcode.plist")
 (subpath "/Library/Apple/System/Library/PrivateFrameworks")
 (subpath "/opt/homebrew") (subpath "/dev") (subpath "/private/etc") (subpath "/private/var/db/dyld"))
(allow file-write* (literal "/dev/null"))
"#,
        );
        profile.push_str(&format!(
            "(allow file-read-data (subpath {}))\n",
            json!(repo)
        ));
        for path in writable {
            profile.push_str(&format!(
                "(allow file-read-data file-write* (subpath {}))\n",
                json!(path)
            ));
        }
        let mut cmd = Command::new("/usr/bin/sandbox-exec");
        cmd.args(["-p", &profile, "/bin/sh", "-c", command]);
        Ok(cmd)
    }
    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new("bwrap");
        cmd.args([
            "--unshare-all",
            "--die-with-parent",
            "--proc",
            "/proc",
            "--dev",
            "/dev",
            "--tmpfs",
            "/tmp",
        ]);
        for path in [
            "/usr",
            "/bin",
            "/sbin",
            "/lib",
            "/lib64",
            "/etc/alternatives",
            "/etc/ld.so.cache",
        ] {
            cmd.args(["--ro-bind-try", path, path]);
        }
        cmd.arg("--ro-bind").arg(&repo).arg(&repo);
        for path in writable {
            cmd.arg("--bind").arg(&path).arg(&path);
        }
        cmd.arg("--chdir")
            .arg(&repo)
            .args(["--", "/bin/sh", "-c", command]);
        Ok(cmd)
    }
    #[cfg(windows)]
    {
        let session = windows_sandbox::Session::open(&repo, writable)?;
        let cmd = session.command(command, env)?;
        *guard = Some(session);
        Ok(cmd)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
    {
        let _ = command;
        Err("No supported worker isolation backend on this platform".into())
    }
}

use crate::verify_runtime::{dialogue, model, VerifyJobRecord};
use nola_tools::process_util::{
    configure_process_group, kill_process_group, try_wait_process_group,
};

const MAX_REQUEST: usize = 256 * 1024;
const MAX_PATCH: usize = 4 * 1024 * 1024;
const MAX_RESULT: usize = MAX_CAPTURED_OUTPUT_BYTES + MAX_PATCH + 8192;

#[derive(serde::Serialize, serde::Deserialize)]
struct Request {
    pin: Option<identity::Pin>,
    job: Option<Value>,
    repo: PathBuf,
    home: PathBuf,
    host: String,
    config: Option<PathBuf>,
    // Supplied only by the supervisor after a trusted relay model RPC.
    relay_reply: Option<Value>,
}

pub(super) struct Outcome {
    pub(super) code: Option<i32>,
    pub(super) summary: String,
    log: Vec<u8>,
    patch: Vec<u8>,
    review: bool,
}

impl Outcome {
    pub(super) fn artifacts(&self, slot: usize, os: &str) -> Vec<(String, &'static str, &[u8])> {
        let mut result = Vec::new();
        if !self.log.is_empty() {
            result.push((
                if self.review {
                    "review.log".into()
                } else {
                    format!("{os}-{slot}.log")
                },
                "text/plain",
                self.log.as_slice(),
            ));
        }
        if !self.patch.is_empty() {
            result.push(("fix.patch".into(), "text/x-diff", self.patch.as_slice()));
        }
        result
    }
    fn write(self) -> std::io::Result<()> {
        let mut stdout = std::io::stdout().lock();
        let header = serde_json::to_vec(&(self.code, self.summary, self.log.len(), self.review))?;
        stdout.write_all(&(header.len() as u32).to_be_bytes())?;
        stdout.write_all(&header)?;
        stdout.write_all(&self.log)?;
        stdout.write_all(&self.patch)?;
        stdout.flush()
    }
    fn decode(bytes: &[u8]) -> Option<Self> {
        let n = u32::from_be_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
        if n > 8188 {
            return None;
        }
        let (code, summary, len, review): (Option<i32>, String, usize, bool) =
            serde_json::from_slice(bytes.get(4..4 + n)?).ok()?;
        let rest = &bytes[4 + n..];
        if len > MAX_CAPTURED_OUTPUT_BYTES || len > rest.len() || rest.len() - len > MAX_PATCH {
            return None;
        }
        Some(Self {
            code,
            summary,
            log: rest[..len].to_vec(),
            patch: rest[len..].to_vec(),
            review,
        })
    }
}

pub(super) fn validate_config(cfg: &WorkerCliConfig) -> Result<(), String> {
    let result = spawn(
        cfg,
        None,
        Path::new(""),
        Path::new(""),
        Duration::from_secs(30),
        &AtomicBool::new(false),
        &AtomicBool::new(false),
        None,
    )?;
    if result.code != Some(0) {
        return Err(super::messages::config().into());
    }
    Ok(())
}

pub(super) fn run(
    cfg: &WorkerCliConfig,
    job: &Value,
    project: &super::WorkerProject,
    home: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    stop: &AtomicBool,
    transport: questions::Transport<'_>,
) -> Result<Outcome, String> {
    if let Some(source) = job["model_source"].as_str() {
        if source != cfg.model_source || job["mode"] != "agent_loop" || !job["command"].is_null() {
            return Err("Worker model source mismatch".into());
        }
    }
    let session = questions::Session {
        transport,
        cfg,
        id: job["job_id"].as_str().ok_or("Missing job ID")?,
        lease: job["lease_id"].as_str().ok_or("Missing lease")?,
        cancel,
        stop,
        deadline: Instant::now() + timeout,
    };
    let mut task = job.clone();
    let fields = task.as_object_mut().ok_or("Invalid job")?;
    for key in ["lease_id", "claimed_token_id", "claimed_by_node_id"] {
        fields.remove(key);
    }
    // Keep the device's private profile out of the transport and receipt.
    if let Some(profile) = &project.private_bot {
        task["assignment"]["profile"] = serde_json::json!(profile);
    }
    spawn(
        cfg,
        Some(task),
        &project.repo,
        home,
        timeout,
        cancel,
        stop,
        Some(&session),
    )
}

fn spawn(
    cfg: &WorkerCliConfig,
    job: Option<Value>,
    repo: &Path,
    home: &Path,
    timeout: Duration,
    cancel: &AtomicBool,
    stop: &AtomicBool,
    session: Option<&questions::Session<'_>>,
) -> Result<Outcome, String> {
    let started = Instant::now();
    let relay_reply = if let (Some(session), Some(task)) = (session, job.as_ref()) {
        if session.stopped() {
            return Err("Runner cancelled".into());
        }
        match session.transport {
            questions::Transport::Relay(relay) if task["model_source"] == "host" => {
                let reply = relay
                    .model(
                        session.id,
                        session.lease,
                        &task["model_config"],
                        timeout,
                        &|| session.stopped(),
                    )
                    .map_err(|_| "Relay host model request failed")?;
                if session.stopped() {
                    return Err("Runner cancelled".into());
                }
                Some(reply)
            }
            _ => None,
        }
    } else {
        None
    };
    let interactive = job.as_ref().is_some_and(questions::interactive);
    let local = job.as_ref().is_none_or(|j| j["model_source"] == "worker");
    let req = Request {
        pin: cfg.pin.as_ref().map(identity::Pin::now),
        job,
        repo: repo.into(),
        home: home.into(),
        host: cfg.host.clone(),
        config: if local { cfg.config_path.clone() } else { None },
        relay_reply,
    };
    let mut bytes = serde_json::to_vec(&req).map_err(|_| "Cannot encode runner request")?;
    if bytes.len() > MAX_REQUEST {
        return Err("Runner request too large".into());
    }
    let mut cmd = Command::new(std::env::current_exe().map_err(|e| e.to_string())?);
    cmd.arg("--internal-verification-runner")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if local {
        // The local model configuration can reference provider environment variables.
        cmd.env_remove("NOLA_WORKER_TOKEN")
            .env_remove("NOLA_WEB_ACCESS_TOKEN");
    } else {
        cmd.env_clear().envs(clean_subprocess_env(home));
    }
    configure_process_group(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Cannot launch runner: {e}"))?;
    let pipe = Mutex::new(child.stdin.take().unwrap());
    let mut stdout = child.stdout.take().unwrap();
    let delegated = req
        .job
        .as_ref()
        .is_some_and(|job| job["model_source"] == "delegated");
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::scope(|scope| {
        let reader_pipe = &pipe;
        let reader = scope.spawn(move || {
            if delegated {
                let mut key = [0; 64];
                stdout.read_exact(&mut key)?;
                let _ = tx.send(key);
            }
            questions::read_result(
                &mut stdout,
                reader_pipe,
                session.filter(|_| interactive),
                MAX_RESULT,
            )
        });
        let mut pipe = pipe.lock().unwrap_or_else(|e| e.into_inner());
        let sent = pipe
            .write_all(&(bytes.len() as u32).to_be_bytes())
            .and_then(|_| pipe.write_all(&bytes));
        bytes.zeroize();
        if delegated && sent.is_ok() {
            // Bind the ticket to the public key returned by this exact child before releasing it.
            let bound = (|| -> Option<()> {
                let key = rx.recv_timeout(Duration::from_secs(5)).ok()?;
                let task = req.job.as_ref()?;
                let id = task["job_id"].as_str()?;
                let client =
                    identity::client(Some(cfg.pin.as_ref()?), Duration::from_secs(5)).ok()?;
                client
                .post(format!("{}/api/workers/jobs/{id}/bind", cfg.host))
                .bearer_auth(&cfg.token)
                .json(&json!({"key":hex::encode(&key[..32]),"recipient":hex::encode(&key[32..]),"ticket":task["runner_ticket"]}))
                .send()
                .ok()?
                .error_for_status()
                .ok()?;
                if cancel.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
                    return None;
                }
                pipe.write_all(&[1]).ok()
            })();
            if bound.is_none() {
                kill_process_group(&mut child, Duration::ZERO);
                return Err("Failed to bind trusted runner".into());
            }
        }
        drop(pipe);
        loop {
            let reason = if sent.is_err() {
                Some("Runner IPC failed")
            } else if cancel.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
                Some("Runner cancelled")
            } else if started.elapsed() >= timeout {
                Some("Verification timed out")
            } else {
                None
            };
            if let Some(reason) = reason {
                kill_process_group(&mut child, Duration::from_millis(300));
                return Err(reason.into());
            }
            match try_wait_process_group(&mut child) {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(_)) => return Err("Runner exited unexpectedly".into()),
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => {
                    kill_process_group(&mut child, Duration::ZERO);
                    return Err("Runner wait failed".into());
                }
            }
        }
        let data = reader
            .join()
            .map_err(|_| "Runner IPC failed")?
            .map_err(|_| "Runner IPC failed")?;
        Outcome::decode(&data).ok_or_else(|| "Invalid runner result".into())
    })
}

pub(crate) fn runner_main() -> Result<u8, String> {
    #[cfg(unix)]
    unsafe {
        if libc::getpid() != libc::getpgrp() {
            return Err("Runner requires a private process group".into());
        }
        let limit = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::setrlimit(libc::RLIMIT_CORE, &limit) != 0 {
            return Err("Cannot disable runner core dumps".into());
        }
    }
    let mut stdin = std::io::stdin();
    let mut header = [0; 4];
    stdin.read_exact(&mut header).map_err(|_| "No supervisor")?;
    let size = u32::from_be_bytes(header) as usize;
    if size > MAX_REQUEST {
        return Err("Invalid frame".into());
    }
    let mut buffer = zeroize::Zeroizing::new(vec![0; size]);
    stdin
        .read_exact(&mut buffer)
        .map_err(|_| "Missing request")?;
    let mut req: Request = serde_json::from_slice(&buffer).map_err(|_| "Invalid request")?;
    drop(buffer);
    let mut recipient = None;
    if let Some(job) = req
        .job
        .as_mut()
        .filter(|job| job["model_source"] == "delegated")
    {
        use ring::signature::{Ed25519KeyPair, KeyPair};
        let id = job["job_id"].as_str().ok_or("Missing job")?;
        let ticket = job["runner_ticket"].as_str().ok_or("Missing ticket")?;
        let mut seed = zeroize::Zeroizing::new([0u8; 32]);
        getrandom::getrandom(&mut *seed).map_err(|_| "Runner randomness unavailable")?;
        let signer = Ed25519KeyPair::from_seed_unchecked(seed.as_ref())
            .map_err(|_| "Cannot create runner identity")?;
        drop(seed);
        let seed = Recipient::new()?;
        let public = seed.public();
        recipient = Some(seed);
        let mut output = std::io::stdout().lock();
        output
            .write_all(signer.public_key().as_ref())
            .and_then(|_| output.write_all(&public))
            .and_then(|_| output.flush())
            .map_err(|_| "No supervisor")?;
        let mut bound = [0u8; 1];
        stdin
            .read_exact(&mut bound)
            .map_err(|_| "Missing runner binding")?;
        if bound != [1] {
            return Err("Runner binding denied".into());
        }
        job["proof"] = json!(hex::encode(signer.sign(
            format!("nola-runner-v3/{id}/{ticket}/{}", hex::encode(public)).as_bytes()
        )));
    }
    let enabled = req.job.as_ref().is_some_and(questions::interactive);
    let replies = questions::monitor(stdin, enabled);
    let mut ask = |text: &str| questions::ask(&replies, text);
    let outcome = execute(
        req,
        recipient,
        enabled.then_some(&mut ask as &mut dialogue::Ask<'_>),
    )
    .unwrap_or_else(|e| Outcome {
        code: Some(-1),
        // The person viewing this job can use a different language from the worker.
        summary: e.chars().take(1024).collect(),
        log: vec![],
        patch: vec![],
        review: false,
    });
    outcome.write().map_err(|_| "Cannot return runner result")?;
    Ok(0)
}

struct SecretRoute(nola_types::ModelRouteConfig);
impl Drop for SecretRoute {
    fn drop(&mut self) {
        self.0.api_key.zeroize();
        for value in self.0.headers.values_mut() {
            value.zeroize();
        }
    }
}

fn execute(
    req: Request,
    recipient: Option<Recipient>,
    ask: Option<&mut dialogue::Ask<'_>>,
) -> Result<Outcome, String> {
    let Some(value) = req.job.as_ref() else {
        let _route = SecretRoute(model::worker_route(req.config, None)?);
        return Ok(Outcome {
            code: Some(0),
            summary: String::new(),
            log: vec![],
            patch: vec![],
            review: false,
        });
    };
    let job: VerifyJobRecord = serde_json::from_value(value.clone()).map_err(|_| "Invalid job")?;
    if job.model_source.is_some() {
        if !job.uses_model() {
            return Err("Invalid model job".into());
        }
        return model_job(&req, &job, value, recipient, ask);
    }
    let command = job
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !matches!(*s, "" | "true"))
        .ok_or("Missing verification command")?;
    let mut env = clean_subprocess_env(&req.home);
    if value["access"] == "read_only" {
        env.insert("GIT_OPTIONAL_LOCKS".into(), "0".into());
    }
    #[cfg(target_os = "macos")]
    if let Ok(output) = Command::new("/usr/bin/xcode-select").arg("-p").output() {
        // Resolve developer tools before the /usr/bin shims. Their lookup
        // cache lives outside the job and must remain unwritable.
        let bin = Path::new(String::from_utf8_lossy(&output.stdout).trim()).join("usr/bin");
        if output.status.success() && bin.is_absolute() && bin.is_dir() {
            let path = env.entry("PATH".into()).or_insert_with(|| "/usr/bin:/bin:/usr/sbin:/sbin".into());
            let mut dirs = std::env::split_paths(path).collect::<Vec<_>>();
            let index = dirs.iter().position(|p| p == Path::new("/usr/bin")).unwrap_or(dirs.len());
            dirs.insert(index, bin);
            if let Ok(joined) = std::env::join_paths(dirs) {
                *path = joined.to_string_lossy().into_owned();
            }
        }
    }
    for key in [
        "TMPDIR",
        "TMP",
        "TEMP",
        "CARGO_HOME",
        "CARGO_TARGET_DIR",
        "UV_CACHE_DIR",
    ] {
        let path = req.home.join(key);
        fs::create_dir_all(&path).map_err(|_| "Cannot prepare scratch space")?;
        env.insert(key.into(), path.to_string_lossy().into_owned());
    }
    #[cfg(windows)]
    let mut session = None;
    let mut cmd = verification_command(
        command,
        &req.repo,
        &req.home,
        value,
        #[cfg(windows)]
        &env,
        #[cfg(windows)]
        &mut session,
    )?;
    // Inherit the runner PGID. The supervisor reaps the whole group even if this process crashes.
    let mut child = cmd
        .current_dir(&req.repo)
        .stdin(Stdio::null())
        .env_clear()
        .envs(env)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Sandbox launch failed: {e}"))?;
    let buf = Arc::new(Mutex::new(CommandOutput::default()));
    let stdout = spawn_bounded_pipe_reader(child.stdout.take().unwrap(), buf.clone(), false);
    let stderr = spawn_bounded_pipe_reader(child.stderr.take().unwrap(), buf.clone(), true);
    let code = child.wait().map_err(|_| "Tool wait failed")?.code();
    #[cfg(windows)]
    if let Some(mut guard) = session {
        guard.close()?;
    }
    // A background descendant can keep the pipe open. Never block completion on it.
    let drain = Instant::now();
    while !(stdout.is_finished() && stderr.is_finished())
        && drain.elapsed() < Duration::from_millis(200)
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    let output = std::mem::take(&mut *buf.lock().unwrap());
    let summary = output.summary(code);
    let log = output.log;
    let mut patch = Vec::new();
    if job.access == nola_engine::VerifyAccessMode::ReadWrite && code == Some(0) {
        let mut diff = Command::new("git")
            .current_dir(&req.repo)
            .env_clear()
            .envs(clean_subprocess_env(&req.home))
            .args(["diff", "--no-ext-diff", "HEAD"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "Cannot launch git diff")?;
        diff.stdout
            .take()
            .unwrap()
            .take(MAX_PATCH as u64 + 1)
            .read_to_end(&mut patch)
            .map_err(|_| "Patch read failed")?;
        if patch.len() > MAX_PATCH {
            let _ = diff.kill();
        }
        if !diff.wait().is_ok_and(|s| s.success()) || patch.is_empty() || patch.len() > MAX_PATCH {
            return Err("Invalid fixer patch".into());
        }
        nola_engine::audit_git_patch(
            std::str::from_utf8(&patch).map_err(|_| "Non-text patch")?,
            &job.touch_paths,
        )?;
    }
    Ok(Outcome {
        code,
        summary,
        log,
        patch,
        review: false,
    })
}

fn model_job(
    req: &Request,
    job: &VerifyJobRecord,
    value: &Value,
    recipient: Option<Recipient>,
    ask: Option<&mut dialogue::Ask<'_>>,
) -> Result<Outcome, String> {
    let source = job.model_source.as_deref().ok_or("Missing model source")?;
    let mut remote = None;
    if source == "delegated" || (source == "host" && req.relay_reply.is_none()) {
        if source == "delegated" && (req.pin.is_none() || !model::secure_endpoint(&req.host)) {
            return Err("Insecure grant transport".into());
        }
        let ticket = value["runner_ticket"]
            .as_str()
            .ok_or("Host does not support runner tickets")?;
        let response = identity::client(
            req.pin.as_ref(),
            Duration::from_secs(job.hard_timeout_sec.clamp(1, 3600)),
        )?
        .post(format!(
            "{}/api/workers/jobs/{}/runner",
            req.host, job.job_id
        ))
        .bearer_auth(ticket)
        .json(&json!({"model_config":value["model_config"],"proof":value["proof"]}))
        .send()
        .map_err(|_| "Runner authorization failed")?;
        if !response.status().is_success() {
            let status = response.status();
            // Only forward known public reasons. A host can return arbitrary
            // diagnostics, including credential or endpoint details.
            if let Ok(reply) = serde_json::from_reader::<_, Value>(response.take(8192)) {
                if reply["message"] == nola_types::data_tier::CHAT_TEXT_ONLY {
                    return Err(nola_types::data_tier::CHAT_TEXT_ONLY.into());
                }
            }
            return Err(format!("Runner authorization failed ({status})"));
        }
        remote = Some(response);
    }
    let (name, output) = if source == "host" {
        let reply: Value = match req.relay_reply.as_ref() {
            Some(reply) => reply.clone(),
            None => remote
                .ok_or("Missing host reply")?
                .json()
                .map_err(|_| "Invalid host model reply")?,
        };
        let name = value["model_config"]["model"]
            .as_str()
            .ok_or("Missing host model")?;
        if reply["model"] != name {
            return Err("Unexpected host model".into());
        }
        (
            name.to_owned(),
            reply["output"]
                .as_str()
                .ok_or("Missing host output")?
                .to_owned(),
        )
    } else {
        let prepared = model::prepare(job, &req.repo, "HEAD")?;
        match source {
            "worker" => {
                let local = SecretRoute(
                    model::worker_route(req.config.clone(), Some(job)).map_err(|_| super::messages::config())?,
                );
                let output = model::infer_prepared_with_questions(
                    None,
                    &local.0,
                    prepared,
                    Arc::new(AtomicBool::new(false)),
                    ask,
                )?;
                (local.0.model.clone(), output)
            }
            "delegated" => {
                #[derive(serde::Deserialize)]
                struct Reply {
                    grant: Grant,
                }
                let mut bytes = Vec::new();
                remote
                    .ok_or("Missing grant")?
                    .take(65537)
                    .read_to_end(&mut bytes)
                    .map_err(|_| "Cannot receive grant")?;
                if bytes.len() > 65536 {
                    return Err("Grant too large".into());
                }
                let Reply { grant } =
                    serde_json::from_slice(&bytes).map_err(|_| "Invalid encrypted grant")?;
                let seed = recipient.ok_or("Missing runner identity")?;
                let ticket = value["runner_ticket"].as_str().ok_or("Missing ticket")?;
                let (mut request, client) = prepared;
                let (name, tools) = {
                    let mut unlocked = grant.open(&seed, &job.job_id, ticket)?;
                    let route = unlocked.route();
                    request.max_output_tokens =
                        route.max_output_tokens.unwrap_or(2048).clamp(1, 4096);
                    (route.model.clone(), route.capabilities.tool_calls)
                };
                let output = dialogue::run_dialogue(
                    request,
                    |request| {
                        let reply = {
                            let mut unlocked = grant.open(&seed, &job.job_id, ticket)?;
                            client
                                .complete_once_with_ephemeral_key(unlocked.route(), request)
                                .map_err(|_| "Verification model call failed")?
                        };
                        // Wipe the credential before both the provider wait and
                        // the coordinator wait. No grant is ever sent across IPC.
                        let mut check = grant.open(&seed, &job.job_id, ticket)?;
                        dialogue::check_reply(reply, check.route())
                    },
                    ask.filter(|_| tools),
                )?;
                (name, output)
            }
            _ => return Err("Unsupported model source".into()),
        }
    };
    let mut result = Outcome {
        code: Some(0),
        // Assigned tasks already expose routing separately. Their result
        // must not include a local connection/model name or a prose prefix.
        summary: if job.assignment.is_some() {
            String::new()
        } else {
            format!("{source} · {name} · ")
        },
        review: true,
        log: vec![],
        patch: vec![],
    };
    if job.access == nola_engine::VerifyAccessMode::ReadWrite {
        let mut patch = output
            .trim()
            .trim_start_matches("```diff")
            .trim_end_matches("```")
            .trim()
            .to_owned();
        patch.push('\n');
        nola_engine::audit_git_patch(&patch, &job.touch_paths)
            .map_err(|_| "Model patch failed scope audit")?;
        let mut file =
            tempfile::NamedTempFile::new_in(&req.home).map_err(|_| "Cannot stage patch")?;
        file.write_all(patch.as_bytes())
            .map_err(|_| "Cannot stage patch")?;
        run_git_local(
            &req.repo,
            &[
                "apply",
                "--check",
                file.path().to_str().ok_or("Invalid path")?,
            ],
        )
        .map_err(|_| "Model patch does not apply")?;
        result.summary.push_str("fix.patch");
        result.patch = patch.into_bytes();
    } else {
        result.summary.extend(output.chars().take(900));
        result.log = output.into_bytes();
    }
    Ok(result)
}
